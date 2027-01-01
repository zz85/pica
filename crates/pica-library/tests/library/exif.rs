//! What a camera writes into a photo about itself.

/// Its name, when a photo was taken, such as "2026:03:04 10:00:00", and the latitude
/// and longitude of where, as far as it knows them.
pub fn exif(camera: Option<&str>, taken: Option<&str>, at: Option<(f64, f64)>) -> Vec<u8> {
    let text = |tag: u16, text: &str| {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        let count = bytes.len() as u32;
        if !bytes.len().is_multiple_of(2) {
            bytes.push(0);
        }
        (tag, 2u16, count, bytes)
    };
    let link = |tag: u16, to: usize| (tag, 4u16, 1u32, (to as u32).to_be_bytes().to_vec());
    let degrees = |tag: u16, value: f64| {
        let millionths = (value.abs() * 1e6).round() as u32;
        let parts = [millionths, 1_000_000, 0, 1, 0, 1];
        let bytes: Vec<u8> = parts.into_iter().flat_map(u32::to_be_bytes).collect();
        (tag, 5u16, 3u32, bytes)
    };
    let side = |positive, negative, value: f64| if value < 0.0 { negative } else { positive };

    let mut all = b"MM\0\x2a\0\0\0\0".to_vec();
    let mut first = Vec::new();
    first.extend(camera.map(|camera| text(0x0110, camera)));
    if let Some(taken) = taken {
        first.push(link(0x8769, all.len()));
        write(&mut all, &[text(0x9003, taken)]);
    }
    if let Some((latitude, longitude)) = at {
        first.push(link(0x8825, all.len()));
        let entries = [
            text(1, side("N", "S", latitude)),
            degrees(2, latitude),
            text(3, side("E", "W", longitude)),
            degrees(4, longitude),
        ];
        write(&mut all, &entries);
    }
    // The header says where the first list is, which has links to the others.
    let start = all.len() as u32;
    all[4..8].copy_from_slice(&start.to_be_bytes());
    write(&mut all, &first);
    all
}

/// Adds a list of entries: a tag, a type, how many there are, and the values.
fn write(all: &mut Vec<u8>, entries: &[(u16, u16, u32, Vec<u8>)]) {
    let after = all.len() + 2 + 12 * entries.len() + 4;
    let mut more: Vec<u8> = Vec::new();
    all.extend((entries.len() as u16).to_be_bytes());
    for (tag, kind, count, bytes) in entries {
        all.extend(tag.to_be_bytes());
        all.extend(kind.to_be_bytes());
        all.extend(count.to_be_bytes());
        if bytes.len() <= 4 {
            all.extend(bytes);
            all.extend(vec![0; 4 - bytes.len()]);
        } else {
            all.extend(((after + more.len()) as u32).to_be_bytes());
            more.extend(bytes);
        }
    }
    all.extend([0; 4]);
    all.extend(more);
}
