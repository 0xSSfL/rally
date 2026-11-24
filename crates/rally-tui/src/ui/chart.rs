//! A small, dumb bar chart: a pure function from buckets to a grid of cells, plus a thin Buffer writer.
//! No ratatui chart widget is used — the usage dashboard draws straight into the dialog's Buffer.

use crate::theme::Rgba;
use crate::ui::text::put;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

/// One plotted cell. `line` is the top cap of a bar, `area` its body, spaces are untouched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgba,
}

/// Round a maximum up to a readable axis label (1, 2, 2.5, 5, 10 × 10^n).
pub fn axis_max(max: f64) -> f64 {
    if !max.is_finite() || max <= 0.0 {
        return 0.0;
    }
    let exp = max.log10().floor();
    let scale = 10f64.powf(exp);
    let unit = max / scale;
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|s| *s >= unit).unwrap_or(10.0);
    step * scale
}

/// The widest a single bar may get. A bucket with more room than this keeps a gutter, so a chart of two
/// buckets reads as two bars instead of one wall of colour.
const MAX_BAR: usize = 4;

/// Pure: build `height` rows of `width` cells from the buckets.
///
/// Each bucket gets an equal column slot. When the slot has room for a gutter (`width >= 2 * len`) the bar
/// is centred in its slot and capped at [`MAX_BAR`] columns, so few buckets (2, 3, 7) still read as separate
/// bars. With more buckets than half the width there is no room for a gutter, so every column samples a
/// bucket and the bars touch, like a dense area chart. Empty buckets stay blank; the tallest bucket reaches
/// the top row when `max` is its rounded axis value. A bar is a solid `█` body under a `▀` cap, so its height
/// is what the eye reads.
pub fn grid(buckets: &[(String, f64)], width: usize, height: usize, max: f64, line: Rgba, area: Rgba) -> Vec<Vec<Cell>> {
    let blank = |ch: char, fg: Rgba| Cell { ch, fg };
    let mut rows = vec![vec![blank(' ', line); width]; height];
    if width == 0 || height == 0 || buckets.is_empty() || max <= 0.0 {
        return rows;
    }
    let n = buckets.len();
    let spaced = width >= n * 2;
    // Paint one bar into columns `start..start+w`. A zero/NaN bucket leaves its columns blank.
    let mut bar = |i: usize, start: usize, w: usize| {
        let value = buckets[i].1;
        if !value.is_finite() || value <= 0.0 {
            return;
        }
        let bars = ((value / max) * height as f64).round().clamp(1.0, height as f64) as usize;
        for x in start..(start + w).min(width) {
            for y in (height - bars)..height {
                rows[y][x] = if y == height - bars { blank('▀', line) } else { blank('█', area) };
            }
        }
    };
    if spaced {
        // One width for every bar, so a series never looks ragged: derived from the smallest slot.
        let base = width / n;
        let w = if n == 1 { base } else { (base.saturating_sub(1)).min(MAX_BAR).max(1) };
        for i in 0..n {
            let lo = i * width / n;
            let hi = (i + 1) * width / n;
            bar(i, lo + (hi - lo - w) / 2, w);
        }
    } else {
        // More buckets than half the width: no room for a gutter, so each column samples a bucket.
        for x in 0..width {
            bar((x * n) / width, x, 1);
        }
    }
    rows
}

/// Draw the plot into `area`. The caller draws the axis labels and ticks around it.
pub fn draw(buf: &mut Buffer, area: Rect, buckets: &[(String, f64)], max: f64, line: Rgba, fill: Rgba) {
    let cells = grid(buckets, area.width as usize, area.height as usize, max, line, fill);
    for (y, row) in cells.iter().enumerate() {
        for (x, cell) in row.iter().enumerate() {
            let (px, py) = (area.x + x as u16, area.y + y as u16);
            buf[(px, py)].reset();
            put(buf, px, py, &cell.ch.to_string(), Style::default().fg(cell.fg.tui()), 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line() -> Rgba {
        Rgba::rgb(255, 255, 255)
    }
    fn area() -> Rgba {
        Rgba::rgb(40, 40, 40)
    }

    /// How many columns of row `y` carry ink.
    fn ink(row: &[Cell]) -> usize {
        row.iter().filter(|c| c.ch != ' ').count()
    }

    /// The ink runs of the bottom row: one run per bar that reaches the axis.
    fn bottom_runs(g: &[Vec<Cell>]) -> Vec<(usize, usize)> {
        let Some(row) = g.last() else { return vec![] };
        let mut out: Vec<(usize, usize)> = Vec::new();
        let mut start: Option<usize> = None;
        for (x, c) in row.iter().enumerate() {
            if c.ch != ' ' {
                start.get_or_insert(x);
            } else if let Some(s) = start.take() {
                out.push((s, x));
            }
        }
        if let Some(s) = start {
            out.push((s, row.len()));
        }
        out
    }

    /// Height (rows with ink) of the bar whose columns are `lo..hi`.
    fn height(g: &[Vec<Cell>], lo: usize, hi: usize) -> usize {
        g.iter().filter(|row| row[lo..hi].iter().any(|c| c.ch != ' ')).count()
    }

    #[test]
    fn axis_rounding() {
        assert_eq!(axis_max(0.0), 0.0);
        assert_eq!(axis_max(-1.0), 0.0);
        assert_eq!(axis_max(3.29), 5.0);
        assert_eq!(axis_max(1.0), 1.0);
        assert_eq!(axis_max(2300.0), 2500.0);
        assert_eq!(axis_max(7.0), 10.0);
    }

    #[test]
    fn empty_single_zero_and_spike() {
        let empty = grid(&[], 4, 3, 10.0, line(), area());
        assert!(empty.iter().flatten().all(|c| c.ch == ' '));
        let single = grid(&[("d".into(), 10.0)], 4, 3, 10.0, line(), area());
        assert_eq!(ink(&single[0]), 4, "one bucket fills the width with one bar");
        assert_eq!(single[0].iter().filter(|c| c.ch == '▀').count(), 4, "the cap is the top row");
        assert_eq!(single[2][0].ch, '█', "the body is solid, not a shaded fill");
        assert!(!single.iter().flatten().any(|c| c.ch == '▒'), "no shaded body any more");
        let zeros = grid(&[("a".into(), 0.0), ("b".into(), 0.0)], 4, 3, 10.0, line(), area());
        assert!(zeros.iter().flatten().all(|c| c.ch == ' '));
        let spike = grid(&[("a".into(), 0.0), ("b".into(), 5.0)], 4, 3, 10.0, line(), area());
        // 5 of 10 over 3 rows rounds to 2 rows of ink, in the column carrying the value.
        let runs = bottom_runs(&spike);
        assert_eq!(runs.len(), 1, "only the non-zero bucket has a bar");
        assert_eq!(spike.iter().filter(|r| ink(r) > 0).count(), 2, "half height of 3 rounds up to 2");
    }

    #[test]
    fn two_buckets_read_as_two_bars_not_one_block() {
        let g = grid(&[("a".into(), 7.0), ("b".into(), 3.0)], 20, 4, 10.0, line(), area());
        let runs = bottom_runs(&g);
        assert_eq!(runs.len(), 2, "two separate bars: {:?}", g.iter().map(|r| r.iter().map(|c| c.ch).collect::<String>()).collect::<Vec<_>>());
        assert!(runs[1].0 > runs[0].1, "a gutter separates them");
        assert!(runs[0].1 - runs[0].0 <= MAX_BAR, "a bar is capped, never stretched into a wall");
        assert!(runs[1].1 - runs[1].0 <= MAX_BAR);
    }

    #[test]
    fn bar_height_is_proportional_to_its_value() {
        let g = grid(&[("full".into(), 10.0), ("half".into(), 5.0), ("quarter".into(), 2.5)], 30, 8, 10.0, line(), area());
        assert_eq!(height(&g, 0, 10), 8, "the tallest value reaches the top");
        assert_eq!(height(&g, 10, 20), 4, "half the value is half the height");
        assert_eq!(height(&g, 20, 30), 2, "a quarter is a quarter");
    }

    #[test]
    fn a_dense_series_still_fills_every_bucket_column() {
        // 90 days in 60 columns: no room for gutters, so every column shows a bucket.
        let buckets: Vec<(String, f64)> = (0..90).map(|i| (i.to_string(), 1.0 + i as f64)).collect();
        let g = grid(&buckets, 60, 4, 100.0, line(), area());
        assert_eq!(ink(&g[3]), 60, "the dense series covers the whole width");
        assert_eq!(g[3][59].ch, '█', "the tallest bucket is solid to the bottom");
    }
}
