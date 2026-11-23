//! A small, dumb area chart: a pure function from buckets to a grid of cells, plus a thin Buffer writer.
//! No ratatui chart widget is used — the usage dashboard draws straight into the dialog's Buffer.

use crate::theme::Rgba;
use crate::ui::text::put;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

/// One plotted cell. `line` is the top of a bar, `area` its body, spaces are untouched.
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

/// Pure: build `height` rows of `width` cells from the buckets. Each bucket gets an equal share of columns.
/// Empty buckets stay blank; the tallest bucket reaches the top row when `max` is its rounded axis value.
pub fn grid(buckets: &[(String, f64)], width: usize, height: usize, max: f64, line: Rgba, area: Rgba) -> Vec<Vec<Cell>> {
    let blank = |ch: char, fg: Rgba| Cell { ch, fg };
    let mut rows = vec![vec![blank(' ', line); width]; height];
    if width == 0 || height == 0 || buckets.is_empty() || max <= 0.0 {
        return rows;
    }
    let n = buckets.len();
    for x in 0..width {
        let i = (x * n) / width;
        let value = buckets[i].1;
        if !value.is_finite() || value <= 0.0 {
            continue;
        }
        let bars = ((value / max) * height as f64).round().clamp(1.0, height as f64) as usize;
        for y in (height - bars)..height {
            rows[y][x] = blank(if y == height - bars { '█' } else { '▒' }, if y == height - bars { line } else { area });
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
        let line = Rgba::rgb(255, 255, 255);
        let area = Rgba::rgb(40, 40, 40);
        let empty = grid(&[], 4, 3, 10.0, line, area);
        assert!(empty.iter().flatten().all(|c| c.ch == ' '));
        let single = grid(&[("d".into(), 10.0)], 4, 3, 10.0, line, area);
        assert_eq!(single[0].iter().filter(|c| c.ch == '█').count(), 4, "one point fills the width");
        assert_eq!(single[2][0].ch, '▒');
        let zeros = grid(&[("a".into(), 0.0), ("b".into(), 0.0)], 4, 3, 10.0, line, area);
        assert!(zeros.iter().flatten().all(|c| c.ch == ' '));
        let spike = grid(&[("a".into(), 0.0), ("b".into(), 5.0)], 4, 3, 10.0, line, area);
        assert_eq!(spike[1].iter().filter(|c| c.ch != ' ').count(), 2, "half height of 3 rounds up to 2");
        assert_eq!(spike[0].iter().filter(|c| c.ch != ' ').count(), 0);
    }
}
