//! Text in columns, for the commands that list something.

use std::ops::Range;

use hotdesk_notice::printable;

/// Makes the text in the cells safe to print. What is in the columns of `right` ends at the same place, so that numbers are
/// easy to compare.
pub fn table<const COLUMNS: usize>(rows: &[[String; COLUMNS]], right: Range<usize>) -> String {
    let rows = rows
        .iter()
        .map(|row| row.each_ref().map(|cell| printable(cell)));
    let rows: Vec<_> = rows.collect();
    let mut widths = [0; COLUMNS];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = cell.chars().count().max(*width);
        }
    }
    let mut shown = String::new();
    for row in &rows {
        let cells = row.iter().zip(widths);
        let cells: Vec<_> = cells
            .enumerate()
            .map(|(column, (cell, width))| {
                if right.contains(&column) {
                    format!("{cell:>width$}")
                } else {
                    format!("{cell:width$}")
                }
            })
            .collect();
        shown.push_str(cells.join("  ").trim_end());
        shown.push('\n');
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_as_wide_as_needed() {
        let rows = [["A", "B"], ["größer", "b"]].map(|row| row.map(ToOwned::to_owned));
        assert_eq!(table(&rows, 0..0), "A       B\ngrößer  b\n");
        assert_eq!(table(&rows, 0..1), "     A  B\ngrößer  b\n");
    }

    #[test]
    fn no_cell_can_look_like_another_line() {
        let rows = [["A", "B"], ["a\nb\x1b", "b"]].map(|row| row.map(ToOwned::to_owned));
        assert_eq!(table(&rows, 0..0), "A           B\na\\nb\\u{1b}  b\n");
    }
}
