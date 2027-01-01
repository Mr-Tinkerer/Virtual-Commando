// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Where the snapshots are in the tree. It grows to the right, and every branch
//! has a line of its own.

use std::collections::HashMap;

use virtual_commando_core::Snapshot;

/// The place of a snapshot, or of the state that the VM is in now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// How many snapshots are before it.
    pub column: usize,
    /// Counted from the top. Between two of them if it has several children.
    pub row: f64,
    /// The index of the one that it is based on.
    pub parent: Option<usize>,
    /// Whether it is on the way to the state that the VM is in now.
    pub is_on_path: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct Layout {
    /// In the order of the snapshots.
    pub places: Vec<Place>,
    /// The state that the VM is in now.
    pub here: Option<Place>,
    /// How many columns and rows there are.
    pub size: (usize, usize),
}

impl Layout {
    /// How many lines there are that end with a snapshot.
    pub fn branches(&self) -> usize {
        let parents: Vec<_> = self.places.iter().filter_map(|it| it.parent).collect();
        let ends = (0..self.places.len()).filter(|index| !parents.contains(index));
        ends.count()
    }
}

fn created(snapshot: &Snapshot) -> i64 {
    snapshot.created.map_or(0, |time| time.0)
}

/// Each snapshot has to come after its parent. One whose parent is missing
/// starts a tree of its own.
pub fn layout(snapshots: &[Snapshot]) -> Layout {
    let here = snapshots.len();
    let current = snapshots.iter().position(|snapshot| snapshot.is_current);
    let mut indexes: HashMap<&str, usize> = HashMap::new();
    let mut parents = Vec::with_capacity(here + 1);
    for (index, snapshot) in snapshots.iter().enumerate() {
        let parent = snapshot.parent.as_deref();
        parents.push(parent.and_then(|parent| indexes.get(parent).copied()));
        indexes.insert(&snapshot.name, index);
    }
    parents.push(current);

    let mut columns = vec![0; here + 1];
    let mut children = vec![Vec::new(); here + 1];
    let mut starts = Vec::new();
    for (index, parent) in parents.iter().enumerate() {
        match parent {
            Some(parent) => {
                columns[index] = columns[*parent] + 1;
                children[*parent].push(index);
            }
            None => starts.push(index),
        }
    }

    // The newest branch is at the bottom, where the VM was before it had a
    // snapshot. `here` stays the last one.
    for children in &mut children {
        children.sort_by_key(|index| snapshots.get(*index).map_or(i64::MAX, created));
    }

    // The ends of all lines get a row each, from the top to the bottom. There
    // can be more snapshots in a line than a recursion could take.
    let mut rows = vec![0.0; here + 1];
    let mut next_row = 0;
    let mut waiting: Vec<usize> = starts.into_iter().rev().collect();
    while let Some(index) = waiting.pop() {
        if children[index].is_empty() {
            rows[index] = next_row as f64;
            next_row += 1;
        }
        waiting.extend(children[index].iter().rev());
    }
    // `here` comes last, but is always an end.
    for index in (0..here).rev() {
        if let (Some(first), Some(last)) = (children[index].first(), children[index].last()) {
            rows[index] = f64::midpoint(rows[*first], rows[*last]);
        }
    }

    let mut is_on_path = vec![false; here + 1];
    let mut next = Some(here);
    while let Some(index) = next {
        is_on_path[index] = true;
        next = parents[index];
    }
    let mut places: Vec<Place> = (0..=here)
        .map(|index| Place {
            column: columns[index],
            row: rows[index],
            parent: parents[index],
            is_on_path: is_on_path[index],
        })
        .collect();
    Layout {
        size: (columns.iter().max().map_or(0, |max| max + 1), next_row),
        here: places.pop(),
        places,
    }
}

/// Where a key goes from one snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Layout {
    /// The index of the next snapshot in `direction`, if there is one.
    pub fn neighbor(&self, from: usize, direction: Direction) -> Option<usize> {
        let place = self.places.get(from)?;
        let others = || (0..self.places.len()).filter(|index| *index != from);
        let distance = |index: &usize| (self.places[*index].row - place.row).abs();
        let nearest = |a: &usize, b: &usize| distance(a).total_cmp(&distance(b));
        match direction {
            Direction::Left => place.parent,
            Direction::Right => {
                let children = || others().filter(|index| self.places[*index].parent == Some(from));
                let on_path = children().find(|index| self.places[*index].is_on_path);
                on_path.or_else(|| children().min_by(nearest))
            }
            Direction::Up | Direction::Down => {
                let is_there = |index: &usize| {
                    let other = &self.places[*index];
                    let is_after = other.row > place.row;
                    other.row != place.row && is_after == (direction == Direction::Down)
                };
                let in_column = |index: &usize| self.places[*index].column == place.column;
                others()
                    .filter(|index| is_there(index) && in_column(index))
                    .min_by(nearest)
                    .or_else(|| others().filter(is_there).min_by(nearest))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use virtual_commando_core::Time;

    use super::*;
    use crate::library::test_snapshots as snapshots;

    /// The column, the row, and whether it is on the path.
    type Short = (usize, f64, bool);

    /// Those of the snapshots, and of the state that the VM is in now.
    fn places(all: &[&str]) -> (Vec<Short>, (usize, f64)) {
        let layout = layout(&snapshots(all));
        let here = layout.here.unwrap();
        assert!(here.is_on_path);
        let places = layout.places.iter();
        let places = places
            .map(|it| (it.column, it.row, it.is_on_path))
            .collect();
        (places, (here.column, here.row))
    }

    #[test]
    fn a_line_stays_a_line() {
        assert_eq!(places(&[]), (vec![], (0, 0.0)));
        let (all, here) = places(&["a", "b < a", "c < b*"]);
        assert_eq!(all, [(0, 0.0, true), (1, 0.0, true), (2, 0.0, true)]);
        assert_eq!(here, (3, 0.0));
    }

    #[test]
    fn branches_get_their_own_rows() {
        // As in the mockup.
        let tree = [
            "install",
            "drivers < install",
            "studio < drivers*",
            "update < drivers",
            "broke < update",
            "clean < update",
        ];
        let (all, here) = places(&tree);
        assert_eq!(
            all,
            [
                (0, 0.75, true),
                (1, 0.75, true),
                (2, 0.0, true),
                (2, 1.5, false),
                (3, 1.0, false),
                (3, 2.0, false)
            ]
        );
        assert_eq!(here, (3, 0.0));
        let layout = layout(&snapshots(&tree));
        assert_eq!(layout.size, (4, 3));
        assert_eq!(layout.branches(), 3);

        let go = |from, direction| layout.neighbor(from, direction);
        assert_eq!(go(0, Direction::Right), Some(1));
        assert_eq!(go(1, Direction::Right), Some(2), "along the path");
        assert_eq!(go(2, Direction::Right), None);
        assert_eq!(go(2, Direction::Down), Some(3));
        assert_eq!(go(3, Direction::Up), Some(2));
        assert_eq!(go(4, Direction::Down), Some(5));
        assert_eq!(go(5, Direction::Left), Some(3));
        assert_eq!(go(0, Direction::Left), None);
        assert_eq!(go(5, Direction::Down), None);
        assert_eq!(go(9, Direction::Down), None);
    }

    #[test]
    fn the_newest_branch_is_at_the_bottom() {
        let mut all = snapshots(&["a", "new < a*", "old < a"]);
        all[1].created = Some(Time::now());
        let layout = layout(&all);
        let rows: Vec<_> = layout.places.iter().map(|place| place.row).collect();
        assert_eq!(rows, [0.5, 1.0, 0.0]);
        assert_eq!(layout.here.unwrap().row, 1.0);
    }

    #[test]
    fn strange_trees_have_a_place_too() {
        // Two starts, a parent that is missing, and no current one.
        let (all, here) = places(&["a", "b", "c < gone", "d < b"]);
        assert_eq!(
            all,
            [
                (0, 0.0, false),
                (0, 1.0, false),
                (0, 2.0, false),
                (1, 1.0, false)
            ]
        );
        assert_eq!(here, (0, 3.0));

        // More than fit on the stack.
        let names: Vec<String> = (0..50_000)
            .map(|index| match index {
                0 => "0".into(),
                _ => format!("{index} < {}", index - 1),
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(layout(&snapshots(&names)).size, (50_000, 2));
    }

    #[test]
    fn no_two_are_in_the_same_place() {
        // Every tree of six snapshots, with each of them as the current one.
        for code in 0..720 * 6 {
            let (mut rest, current) = (code / 6, code % 6);
            let mut all = snapshots(&["0", "1", "2", "3", "4", "5"]);
            for (index, snapshot) in all.iter_mut().enumerate().skip(1) {
                snapshot.parent = Some((rest % index).to_string());
                rest /= index;
            }
            all[current].is_current = true;
            let layout = layout(&all);
            let mut places: Vec<_> = layout.places.iter().chain(&layout.here).collect();
            for place in &places {
                if let Some(parent) = place.parent {
                    assert_eq!(place.column, layout.places[parent].column + 1);
                }
                assert!(place.row < layout.size.1 as f64 && place.column < layout.size.0);
            }
            places.sort_by(|a, b| (a.column, a.row).partial_cmp(&(b.column, b.row)).unwrap());
            for two in places.windows(2) {
                let is_apart = two[0].column != two[1].column || two[1].row - two[0].row >= 1.0;
                assert!(is_apart, "{all:#?}");
            }
        }
    }
}
