//! A single row of photos, such as the one below an open photo.

use crate::layout::{Area, Layout, Plan, gap};
use pica_library::Stack;
use std::{ops::Range, sync::Arc};

/// Photos of a strip can only be drawn if they're at most this far apart in the list.
const MOST: u32 = 1024;
/// How much is seen of the next shot above those there's room for.
const PEEK: f64 = 0.35;
/// Where photos are that can't be seen: far from any screen.
const HIDDEN: Area = Area {
    x: -1e6,
    y: -1e6,
    width: 1.0,
    height: 1.0,
};

/// Which photos share a place in a strip: the shots of each stack that's unfolded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Columns {
    photos: u32,
    /// Ordered, and only those with several shots.
    shared: Vec<Shared>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Shared {
    /// The position of its first shot.
    first: u32,
    shots: u32,
    /// Which column it is.
    column: u32,
}

impl Columns {
    /// `stacks` is empty if there are none.
    pub fn new(photos: u32, stacks: &[Stack]) -> Self {
        let mut shared: Vec<Shared> = Vec::new();
        // How many shots aren't the first of theirs.
        let mut others = 0;
        let mut first = None;
        for (at, stack) in (0..).zip(stacks) {
            match (stack, first) {
                (Stack::Follows(_), Some(first)) => {
                    others += 1;
                    match shared.last_mut().filter(|last| last.first == first) {
                        Some(last) => last.shots += 1,
                        None => shared.push(Shared {
                            first,
                            shots: 2,
                            column: first + 1 - others,
                        }),
                    }
                }
                (Stack::Unfolded(_), _) => first = Some(at),
                _ => first = None,
            }
        }
        Self { photos, shared }
    }

    pub fn count(&self) -> u32 {
        match self.photos.checked_sub(1) {
            Some(last) => self.column_of(last) + 1,
            None => 0,
        }
    }

    /// The last one that begins at a position or before.
    fn before(&self, position: u32) -> Option<&Shared> {
        let after = self.shared.partition_point(|s| s.first <= position);
        self.shared[..after].last()
    }

    pub fn column_of(&self, position: u32) -> u32 {
        match self.before(position) {
            None => position,
            Some(last) => last.column + (position - last.first).saturating_sub(last.shots - 1),
        }
    }

    /// The positions of all photos that share a column with this one.
    pub fn shots_of(&self, position: u32) -> Range<u32> {
        let shared = self.before(position).map(|s| s.first..s.first + s.shots);
        let shared = shared.filter(|shots| shots.contains(&position));
        shared.unwrap_or(position..position + 1)
    }

    /// The positions of all photos in a column.
    pub fn shots_in(&self, column: u32) -> Range<u32> {
        let after = self.shared.partition_point(|s| s.column <= column);
        match self.shared[..after].last() {
            Some(s) if s.column == column => s.first..s.first + s.shots,
            Some(s) => {
                let position = s.first + s.shots + (column - s.column - 1);
                position..position + 1
            }
            None => column..column + 1,
        }
    }
}

/// A row of photos that's drawn over something else. An unfolded stack takes the
/// place of a single photo, and its shots can rise from there.
#[derive(Clone, Debug, PartialEq)]
pub struct Strip {
    pub columns: Arc<Columns>,
    /// The column in the middle. Can be between two.
    pub middle: f64,
    /// Where the row goes. Cells are as high as it is.
    pub area: Area,
    /// How much of it can be seen, from 0 to 1.
    pub alpha: f64,
    /// The position of the photo that's open. It's the one in the row if it shares
    /// its column.
    pub open: Option<u32>,
    /// How far the shots in its column have risen, from 0 to 1.
    pub risen: f64,
    /// How many shots there's room for above the row, and how many have gone down
    /// past it to make room.
    pub room: u32,
    pub past: f64,
}

impl Strip {
    /// Everything it draws into: the row, and above it room for what has risen.
    pub fn canvas(&self) -> Area {
        let above = self.above();
        Area {
            y: self.area.y - above,
            height: self.area.height + above,
            ..self.area
        }
    }

    /// How high the room above the row is.
    fn above(&self) -> f64 {
        ((self.room as f64 + PEEK) * self.area.height).round()
    }

    /// The left edge of a column, from the one of the strip.
    fn left(&self, column: u32) -> f64 {
        let cell = self.area.height;
        self.area.width / 2.0 + (column as f64 - self.middle - 0.5) * cell
    }

    /// The shots that have risen, if there are any.
    pub fn risen(&self) -> Option<Range<u32>> {
        let shots = self.columns.shots_of(self.open?);
        (self.risen > 0.0 && shots.len() > 1).then_some(shots)
    }

    /// Where the shots are that have risen, without the one in the row.
    pub fn tower(&self) -> Option<Area> {
        let (shots, cell) = (self.risen()?, self.area.height);
        let left = shots.end as f64 - 1.0 - shots.start as f64 - self.past;
        let height = left.min(self.room as f64 + PEEK) * self.risen * cell;
        Some(Area {
            x: self.area.x + self.left(self.columns.column_of(shots.start)),
            y: self.area.y - height,
            width: cell - gap(cell),
            height,
        })
    }

    /// Where photos are, from the top left of the canvas.
    pub fn layout(&self) -> Layout {
        let cell = self.area.height;
        let row = self.above();
        let across = self.area.width / cell / 2.0;
        let count = self.columns.count();
        let first = (self.middle + 0.5 - across).floor().max(0.0) as u32;
        let end = ((self.middle + 0.5 + across).ceil().max(0.0) as u32).min(count);
        let first = first.min(end);
        let place = |x: f64, y: f64| Area {
            x,
            y,
            width: cell,
            height: cell,
        };
        let risen = self.risen();
        let mut places = Places {
            first: match first < end {
                true => self.columns.shots_in(first).start,
                false => 0,
            },
            slots: Vec::new(),
            risen: risen.clone().unwrap_or(0..0),
            row,
        };
        for column in first..end {
            let shots = self.columns.shots_in(column);
            let x = self.left(column);
            if risen.as_ref() == Some(&shots) {
                places.slots.extend(shots.map(|position| {
                    let up = (position - places.risen.start) as f64 - self.past;
                    match up > -1.0 && up < self.room as f64 + 1.0 + PEEK {
                        true => place(x, row - up * self.risen * cell),
                        false => HIDDEN,
                    }
                }));
                continue;
            }
            let open = self.open.filter(|open| shots.contains(open));
            let front = open.unwrap_or(shots.start);
            places.slots.extend(shots.map(|position| {
                if position == front {
                    place(x, row)
                } else {
                    HIDDEN
                }
            }));
        }
        places.keep_around(self.open);
        Layout {
            plan: Plan::Places(Arc::new(places)),
            cell,
            x: 0.0,
            y: 0.0,
            alpha: self.alpha,
        }
    }

    /// The photo at a place on the target.
    pub fn hit(&self, x: f64, y: f64) -> Option<u32> {
        let canvas = self.canvas();
        let inside = canvas.contains(x, y);
        let hit = || {
            self.layout()
                .hit(x - canvas.x, y - canvas.y, self.columns.photos)
        };
        inside.then(hit).flatten()
    }
}

/// Photos from one position on, each where it's put.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    pub first: u32,
    pub slots: Vec<Area>,
    /// The shots that are above each other instead of beside.
    pub risen: Range<u32>,
    /// How far down the row is that they rise from.
    pub row: f64,
}

impl Places {
    pub fn range(&self) -> Range<u32> {
        self.first..self.first + self.slots.len() as u32
    }

    pub fn slot_of(&self, position: u32) -> Area {
        let at = position.checked_sub(self.first);
        let slot = at.and_then(|at| self.slots.get(at as usize));
        slot.copied().unwrap_or(HIDDEN)
    }

    pub fn hit(&self, x: f64, y: f64) -> Option<u32> {
        let at = self.slots.iter().rposition(|slot| slot.contains(x, y))?;
        Some(self.first + at as u32)
    }

    /// Leaves out what's too far away to be drawn together with a photo.
    fn keep_around(&mut self, open: Option<u32>) {
        let all = self.range();
        let middle = open.unwrap_or(all.start + all.len() as u32 / 2);
        let start = middle.saturating_sub(MOST / 2).clamp(all.start, all.end);
        let end = (start + MOST).min(all.end);
        self.slots.truncate((end - all.start) as usize);
        self.slots.drain(..(start - all.start) as usize);
        self.first = start;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Stack::{Folded, Follows, No, Unfolded};

    /// The second and the sixth column have several shots.
    fn stacks() -> Vec<Stack> {
        let (three, two) = (Follows(3), Follows(2));
        let rest = [No, Folded(4), Unfolded(1), Unfolded(2), two, No];
        [vec![No, Unfolded(3), three, three], rest.to_vec()].concat()
    }

    fn strip(open: u32, risen: f64) -> Strip {
        let columns = Arc::new(Columns::new(10, &stacks()));
        Strip {
            middle: columns.column_of(open) as f64,
            columns,
            area: Area {
                x: 10.0,
                y: 500.0,
                width: 350.0,
                height: 50.0,
            },
            alpha: 1.0,
            open: Some(open),
            risen,
            room: 8,
            past: 0.0,
        }
    }

    #[test]
    fn shots_of_an_unfolded_stack_share_a_column() {
        let columns = Columns::new(10, &stacks());
        let of: Vec<u32> = (0..10).map(|at| columns.column_of(at)).collect();
        assert_eq!(of, [0, 1, 1, 1, 2, 3, 4, 5, 5, 6]);
        assert_eq!(columns.count(), 7);
        for position in 0..10 {
            let shots = columns.shots_in(of[position as usize]);
            assert_eq!(shots, columns.shots_of(position));
            assert!(shots.contains(&position));
            assert!(
                shots
                    .clone()
                    .all(|at| of[at as usize] == of[position as usize])
            );
        }
        // Without any, each has its own.
        let plain = Columns::new(5, &[]);
        assert_eq!((plain.column_of(3), plain.count()), (3, 5));
        assert_eq!(plain.shots_in(4), 4..5);
        assert_eq!(Columns::new(0, &[]).count(), 0);
        // One that has lost the first of its stack is by itself.
        let torn = Columns::new(3, &[Unfolded(3), No, Follows(3)]);
        assert_eq!(torn.count(), 3);
    }

    #[test]
    fn shots_rise_from_the_strip() {
        let flat = strip(2, 0.0);
        let seen = |strip: &Strip| {
            let layout = strip.layout();
            let places = (0..10).map(|at| layout.slot_of(at));
            places
                .map(|p| (p.x > -1e5).then_some((p.x, p.y)))
                .collect::<Vec<_>>()
        };
        let row = |x: f64| Some((x, 418.0));
        // The open one is in the middle, and stands for its stack.
        let beside = [row(200.0), row(250.0), row(300.0)];
        let want = [&[row(100.0), None, row(150.0), None][..], &beside].concat();
        assert_eq!(seen(&flat)[..7], want);
        assert_eq!(seen(&flat)[7..], [None, None, None]);
        assert!(flat.tower().is_none());

        let risen = strip(2, 1.0);
        let up = |by: f64| Some((150.0, 418.0 - by));
        let want = [&[row(100.0), up(0.0), up(50.0), up(100.0)][..], &beside].concat();
        assert_eq!(seen(&risen)[..7], want);
        let tower = risen.tower().unwrap();
        assert_eq!((tower.x, tower.y, tower.height), (160.0, 400.0, 100.0));
        // All of them can be clicked, and nothing is beside those above.
        let hit = |x: f64, y: f64| risen.hit(x, y);
        assert_eq!(hit(170.0, 510.0), Some(1));
        assert_eq!(hit(170.0, 460.0), Some(2));
        assert_eq!(hit(170.0, 410.0), Some(3));
        assert_eq!((hit(170.0, 390.0), hit(220.0, 460.0)), (None, None));
        assert_eq!((hit(220.0, 510.0), hit(120.0, 510.0)), (Some(4), Some(0)));
        // Half of the way up.
        assert_eq!(seen(&strip(2, 0.5))[3], up(50.0));
    }

    #[test]
    fn long_stacks_move_past_the_row() {
        let stacks: Vec<Stack> = (0..3000)
            .map(|at| {
                if at == 0 {
                    Unfolded(3000)
                } else {
                    Follows(3000)
                }
            })
            .collect();
        let columns = Arc::new(Columns::new(3000, &stacks));
        let strip = Strip {
            columns,
            middle: 0.0,
            open: Some(1504),
            past: 1500.0,
            ..strip(2, 1.0)
        };
        let layout = strip.layout();
        let run = layout.visible(450.0, 3000);
        assert!(run.len() <= MOST as usize && run.contains(&1504));
        let seen: Vec<u32> = run.filter(|at| layout.slot_of(*at).x > -1e5).collect();
        assert_eq!(seen, (1500..1510).collect::<Vec<_>>());
        assert_eq!(layout.slot_of(1504).y, 218.0);
        // The next one can be seen a little.
        assert_eq!(strip.tower().unwrap().height, 417.5);
        let end = Strip {
            past: 2991.0,
            ..strip
        };
        assert_eq!(end.tower().unwrap().height, 400.0);
    }
}
