//! Lays a commit list out in lanes for the history's branch graph.
//!
//! Each commit gets a column for its dot. An edge runs from a column at one row's centre to a
//! column at the next row's centre; a row stores the edges arriving from the row above (`up`)
//! and leaving for the row below (`down`), so each row can draw its own slice: the lower half
//! of its `down` edges and the upper half of its `up` edges.

use crate::CommitSummary;

/// A line between the centres of two adjacent rows. A row's edges are sorted by `(from, to)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    /// Column at the upper row's centre.
    pub from: usize,
    /// Column at the lower row's centre.
    pub to: usize,
    /// Index into the graph palette.
    pub color: usize,
}

/// One commit's slice of the graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRow {
    /// The column of the commit's dot.
    pub node: usize,
    /// The dot's palette index.
    pub color: usize,
    /// Edges from the row above to this one.
    pub up: Vec<Edge>,
    /// Edges from this row to the one below. In the last row, edges to parents beyond the list.
    pub down: Vec<Edge>,
}

impl GraphRow {
    /// How many columns this row draws in.
    pub fn width(&self) -> usize {
        self.up.iter().chain(&self.down).flat_map(|e| [e.from, e.to]).chain([self.node]).max().map_or(0, |m| m + 1)
    }
}

/// A lane waiting for the commit `id`.
struct Lane {
    id: String,
    color: usize,
}

/// A line leaving the current row at column `from`, headed down lane `lane`.
struct Seg {
    from: usize,
    lane: usize,
}

fn free_slot(lanes: &mut Vec<Option<Lane>>) -> usize {
    match lanes.iter().position(Option::is_none) {
        Some(i) => i,
        None => {
            lanes.push(None);
            lanes.len() - 1
        }
    }
}

/// Lays out `commits`, listed children before parents (as [`crate::Repo::log`] gives them).
/// Returns one row per commit.
pub fn layout(commits: &[CommitSummary]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<Lane>> = Vec::new();
    let mut pending: Vec<Seg> = Vec::new();
    let mut next_color = 0;
    let mut rows: Vec<GraphRow> = Vec::with_capacity(commits.len());

    for c in commits {
        let waiting = |l: &Option<Lane>| l.as_ref().is_some_and(|l| l.id == c.id);
        let (col, color) = match lanes.iter().position(waiting) {
            Some(i) => (i, lanes[i].as_ref().map_or(0, |l| l.color)),
            None => {
                // Nothing leads here: a branch tip starts a lane of its own.
                let i = free_slot(&mut lanes);
                next_color += 1;
                (i, next_color - 1)
            }
        };

        // Every lane that was waiting for this commit ends at its dot; the rest pass by.
        let mut up: Vec<Edge> = pending
            .iter()
            .filter_map(|s| {
                let lane = lanes[s.lane].as_ref()?;
                let to = if lane.id == c.id { col } else { s.lane };
                Some(Edge { from: s.from, to, color: lane.color })
            })
            .collect();
        up.sort_by_key(|e| (e.from, e.to));
        if let Some(prev) = rows.last_mut() {
            prev.down = up.clone();
        }
        for l in lanes.iter_mut() {
            if waiting(l) {
                *l = None;
            }
        }

        let mut next: Vec<Seg> =
            lanes.iter().enumerate().filter(|(_, l)| l.is_some()).map(|(j, _)| Seg { from: j, lane: j }).collect();
        for (k, p) in c.parents.iter().enumerate() {
            if k == 0 {
                // The first parent continues this commit's lane and colour.
                lanes[col] = Some(Lane { id: p.clone(), color });
                next.push(Seg { from: col, lane: col });
            } else if let Some(j) = lanes.iter().position(|l| l.as_ref().is_some_and(|l| &l.id == p)) {
                // A merge from a branch already drawn: join its lane.
                next.push(Seg { from: col, lane: j });
            } else {
                let j = free_slot(&mut lanes);
                lanes[j] = Some(Lane { id: p.clone(), color: next_color });
                next_color += 1;
                next.push(Seg { from: col, lane: j });
            }
        }
        while matches!(lanes.last(), Some(None)) {
            lanes.pop();
        }

        rows.push(GraphRow { node: col, color, up, down: Vec::new() });
        pending = next;
    }

    // Parents past the end of the list: run their lanes straight down off the last row.
    if let Some(last) = rows.last_mut() {
        last.down = pending
            .iter()
            .filter_map(|s| Some(Edge { from: s.from, to: s.lane, color: lanes.get(s.lane)?.as_ref()?.color }))
            .collect();
        last.down.sort_by_key(|e| (e.from, e.to));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(id: &str, parents: &[&str]) -> CommitSummary {
        CommitSummary {
            id: id.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            labels: Vec::new(),
            summary: id.into(),
            author: String::new(),
            time: 0,
        }
    }

    fn e(from: usize, to: usize, color: usize) -> Edge {
        Edge { from, to, color }
    }

    #[test]
    fn a_straight_history_is_one_lane() {
        let rows = layout(&[commit("c", &["b"]), commit("b", &["a"]), commit("a", &[])]);
        assert!(rows.iter().all(|r| r.node == 0 && r.color == 0));
        assert_eq!(rows[0].up, []);
        assert_eq!(rows[0].down, [e(0, 0, 0)]);
        assert_eq!(rows[1].up, [e(0, 0, 0)]);
        assert_eq!(rows[2].down, [], "a root commit ends its lane");
    }

    #[test]
    fn a_merge_opens_a_lane_for_its_second_parent_and_it_rejoins_at_the_fork() {
        //   m        merge of a and b
        //   |\
        //   a |
        //   | b
        //   |/
        //   o        base
        let rows = layout(&[
            commit("m", &["a", "b"]),
            commit("a", &["o"]),
            commit("b", &["o"]),
            commit("o", &[]),
        ]);
        let nodes: Vec<_> = rows.iter().map(|r| r.node).collect();
        assert_eq!(nodes, [0, 0, 1, 0]);
        assert_eq!(rows[0].down, [e(0, 0, 0), e(0, 1, 1)], "the merge sends a line to each parent");
        assert_eq!(rows[1].down, [e(0, 0, 0), e(1, 1, 1)], "b's lane passes a by");
        assert_eq!(rows[2].down, [e(0, 0, 0), e(1, 0, 1)], "both lanes meet at o");
        assert_eq!(rows[2].color, 1);
        assert_eq!(rows.iter().map(GraphRow::width).max(), Some(2));
    }

    #[test]
    fn two_branch_tips_get_their_own_lanes_and_colours() {
        let rows = layout(&[commit("x", &["o"]), commit("y", &["o"]), commit("o", &[])]);
        assert_eq!((rows[0].node, rows[0].color), (0, 0));
        assert_eq!((rows[1].node, rows[1].color), (1, 1));
        assert_eq!(rows[1].up, [e(0, 0, 0)], "x's lane passes y by");
        assert_eq!(rows[1].down, [e(0, 0, 0), e(1, 0, 1)]);
        assert_eq!(rows[2].node, 0);
    }

    #[test]
    fn a_freed_lane_is_reused() {
        // y's lane ends at o2; z later starts a new tip and takes the free column 1.
        let rows = layout(&[
            commit("x", &["o2"]),
            commit("y", &["o2"]),
            commit("o2", &["o1"]),
            commit("z", &["o1"]),
            commit("o1", &[]),
        ]);
        assert_eq!(rows[3].node, 1);
        assert_eq!(rows.iter().map(GraphRow::width).max(), Some(2));
    }

    #[test]
    fn parents_past_the_list_run_off_the_bottom() {
        let rows = layout(&[commit("m", &["a", "b"])]);
        assert_eq!(rows[0].down, [e(0, 0, 0), e(0, 1, 1)]);
    }
}
