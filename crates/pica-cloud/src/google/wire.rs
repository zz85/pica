//! Protocol buffers without a description. All that's known about Google's
//! messages is which number means what.

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value as Json;

/// A message that's being put together.
#[derive(Clone, Debug, Default)]
pub struct Message(Vec<u8>);

impl Message {
    fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.0.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }

    fn put_int(&mut self, field: u32, value: u64) {
        self.varint(u64::from(field) << 3);
        self.varint(value);
    }

    fn put_bytes(&mut self, field: u32, value: &[u8]) {
        self.varint(u64::from(field) << 3 | 2);
        self.varint(value.len() as u64);
        self.0.extend_from_slice(value);
    }

    pub fn int(mut self, field: u32, value: u64) -> Self {
        self.put_int(field, value);
        self
    }

    pub fn bytes(mut self, field: u32, value: &[u8]) -> Self {
        self.put_bytes(field, value);
        self
    }

    pub fn text(self, field: u32, value: &str) -> Self {
        self.bytes(field, value.as_bytes())
    }

    pub fn message(self, field: u32, value: &Message) -> Self {
        self.bytes(field, &value.0)
    }

    /// Once for each.
    pub fn each<T>(self, field: u32, all: &[T], message: impl Fn(&T) -> Message) -> Self {
        let add = |list: Self, one| list.message(field, &message(one));
        all.iter().fold(self, add)
    }

    /// Reads `{"1": {"2": 3, "4": ["a", "b"]}}`, where names are numbers.
    pub fn from_json(json: &Json) -> Result<Self> {
        let fields = json.as_object().context("not a message")?;
        let numbered = fields.iter().map(|(n, value)| Ok((n.parse()?, value)));
        let mut fields: Vec<(u32, &Json)> = numbered.collect::<Result<_>>()?;
        fields.sort_unstable_by_key(|(n, _)| *n);
        let mut message = Self::default();
        for (number, value) in fields {
            let values = match value {
                Json::Array(values) => &values[..],
                one => std::slice::from_ref(one),
            };
            for value in values {
                match value {
                    Json::Number(n) => {
                        let n = n.as_u64().context("not a whole number")?;
                        message.put_int(number, n);
                    }
                    Json::String(text) => message.put_bytes(number, text.as_bytes()),
                    Json::Object(_) => message.put_bytes(number, &Self::from_json(value)?.0),
                    _ => bail!("a field can't be {value}"),
                }
            }
        }
        Ok(message)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Value<'a> {
    Int(u64),
    /// Four bytes: a number, or a fraction.
    Fixed(u32),
    Bytes(&'a [u8]),
    /// Eight bytes, which nothing here needs.
    Long,
}

/// The fields of a message, or of a part of one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    /// Takes in a whole message, unless it isn't one.
    pub fn new(data: &'a [u8]) -> Result<Self> {
        let mut rest = data;
        while !rest.is_empty() {
            next(&mut rest).context("Google Photos gave an unexpected answer")?;
        }
        Ok(Self(data))
    }

    fn iter(self) -> impl Iterator<Item = (u32, Value<'a>)> {
        let mut rest = self.0;
        std::iter::from_fn(move || next(&mut rest))
    }

    /// The last one counts if there are several.
    fn value(self, path: &[u32]) -> Option<Value<'a>> {
        let (last, parents) = path.split_last()?;
        let mut here = self;
        for number in parents {
            here = here.all(*number).last()?;
        }
        let found = here.iter().filter(|(number, _)| number == last);
        found.last().map(|(_, value)| value)
    }

    /// Everything with this number that can be a message.
    pub fn all(self, field: u32) -> impl Iterator<Item = Fields<'a>> {
        self.iter().filter_map(move |(number, value)| match value {
            Value::Bytes(data) if number == field => Some(Fields(data)),
            _ => None,
        })
    }

    pub fn at(self, path: &[u32]) -> Option<Fields<'a>> {
        self.bytes(path).map(Fields)
    }

    pub fn has(self, path: &[u32]) -> bool {
        self.value(path).is_some()
    }

    pub fn int(self, path: &[u32]) -> Option<u64> {
        match self.value(path)? {
            Value::Int(n) => Some(n),
            Value::Fixed(n) => Some(n.into()),
            _ => None,
        }
    }

    pub fn fraction(self, path: &[u32]) -> Option<f32> {
        match self.value(path)? {
            Value::Fixed(bits) => Some(f32::from_bits(bits)),
            _ => None,
        }
    }

    pub fn bytes(self, path: &[u32]) -> Option<&'a [u8]> {
        match self.value(path)? {
            Value::Bytes(data) => Some(data),
            _ => None,
        }
    }

    /// Nothing if it's empty.
    pub fn text(self, path: &[u32]) -> Option<&'a str> {
        let text = std::str::from_utf8(self.bytes(path)?).ok()?;
        (!text.is_empty()).then_some(text)
    }

    /// How many fields have this number.
    pub fn count(self, field: u32) -> usize {
        self.iter().filter(|(number, _)| *number == field).count()
    }
}

/// Takes the next field off. Nothing if there's none, or it makes no sense.
fn next<'a>(rest: &mut &'a [u8]) -> Option<(u32, Value<'a>)> {
    let tag = varint(rest)?;
    let number = u32::try_from(tag >> 3).ok().filter(|n| *n > 0)?;
    let mut take = |count: u64| {
        let (taken, left) = rest.split_at_checked(usize::try_from(count).ok()?)?;
        *rest = left;
        Some(taken)
    };
    let value = match tag & 7 {
        0 => Value::Int(varint(rest)?),
        1 => take(8).map(|_| Value::Long)?,
        2 => {
            let length = varint(rest)?;
            let (taken, left) = rest.split_at_checked(usize::try_from(length).ok()?)?;
            *rest = left;
            Value::Bytes(taken)
        }
        5 => Value::Fixed(u32::from_le_bytes(take(4)?.try_into().ok()?)),
        _ => return None,
    };
    Some((number, value))
}

fn varint(rest: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (byte, left) = rest.split_first()?;
        *rest = left;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// What a finished upload is called until it's in the library. It has to be
/// passed on exactly as it came.
pub fn check_receipt(receipt: &[u8]) -> Result<()> {
    let fields = Fields::new(receipt)?;
    let once = fields.count(1) == 1 && fields.count(2) == 1;
    let known = fields.int(&[1]) == Some(2);
    let full = fields.bytes(&[2]).is_some_and(|data| !data.is_empty());
    ensure!(once && known && full, "Google Photos didn't take the file");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn messages_come_out_as_they_went_in() {
        // The example from Google's own description of the format.
        assert_eq!(
            Message::default().int(1, 150).as_bytes(),
            [0x08, 0x96, 0x01]
        );
        let inner = Message::default().text(1, "a").text(1, "b").int(3, 1 << 40);
        let bytes = Message::default()
            .int(1, u64::MAX)
            .message(2, &inner)
            .bytes(20, &[0xff, 0])
            .each(5, &[7, 8], |n| Message::default().int(1, *n));
        let read = Fields::new(bytes.as_bytes()).unwrap();
        assert_eq!(read.int(&[1]).map(|n| n as i64), Some(-1));
        assert_eq!(read.text(&[2, 1]), Some("b"));
        assert_eq!(read.int(&[2, 3]), Some(1 << 40));
        assert_eq!(read.bytes(&[20]), Some(&[0xff, 0][..]));
        assert_eq!(read.text(&[20]), None);
        let all: Vec<_> = read.all(5).filter_map(|m| m.int(&[1])).collect();
        assert_eq!((all, read.count(5)), (vec![7, 8], 2));
        assert!(!read.has(&[2, 9]) && !read.has(&[1, 1]) && !read.has(&[]));
    }

    #[test]
    fn json_becomes_the_same_message() {
        let json = json!({"10": [1, 2], "2": {"1": "x", "3": {}}, "1": 5});
        let inner = Message::default().text(1, "x").text(3, "");
        let same = Message::default().int(1, 5).message(2, &inner);
        let same = same.int(10, 1).int(10, 2);
        let read = Message::from_json(&json).unwrap();
        assert_eq!(read.as_bytes(), same.as_bytes());
        for wrong in [
            json!([1]),
            json!({"a": 1}),
            json!({"1": -1}),
            json!({"1": null}),
        ] {
            assert!(Message::from_json(&wrong).is_err());
        }
    }

    #[test]
    fn nonsense_is_noticed_and_never_read_past_its_end() {
        for wrong in [
            &[0x08][..],
            &[0x0a, 5, 1],
            &[0x0d, 1, 2],
            &[0x00, 1],
            &[0x0b],
            &[0xff; 12],
            &[
                0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1,
            ],
        ] {
            assert!(Fields::new(wrong).is_err(), "{wrong:?}");
            assert_eq!(Fields(wrong).iter().count(), 0);
        }
        assert!(Fields::new(&[]).is_ok());
    }

    #[test]
    fn a_receipt_has_to_be_one() {
        let receipt = |version, data: &[u8]| Message::default().int(1, version).bytes(2, data);
        assert!(check_receipt(receipt(2, b"x").as_bytes()).is_ok());
        assert!(check_receipt(receipt(3, b"x").as_bytes()).is_err());
        assert!(check_receipt(receipt(2, b"").as_bytes()).is_err());
        assert!(check_receipt(receipt(2, b"x").int(1, 2).as_bytes()).is_err());
        assert!(check_receipt(b"<html>").is_err());
    }
}
