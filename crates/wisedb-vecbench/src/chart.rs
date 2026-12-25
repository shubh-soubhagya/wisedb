//! CSV files se recall-vs-QPS chart (SVG). x = recall@10, y = single-thread QPS (log scale).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use plotters::prelude::*;

/// Ek line: (naam, (recall, qps) points).
pub type Series = (String, Vec<(f64, f64)>);

/// CSV se `recall10` aur `col` (jaise `qps_1t`) ke points.
pub fn read_series(path: &Path, label: &str, col: &str) -> io::Result<Series> {
    let text = fs::read_to_string(path)?;
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().unwrap_or_default().split(',').collect();
    let find = |name: &str| {
        head.iter().position(|h| *h == name).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, format!("column {name} nahi"))
        })
    };
    let (xi, yi) = (find("recall10")?, find(col)?);
    let points = lines
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            Some((f.get(xi)?.parse().ok()?, f.get(yi)?.parse().ok()?))
        })
        .collect();
    Ok((label.to_string(), points))
}

/// SVG chart likho.
pub fn draw(out: &Path, title: &str, series: &[Series]) -> io::Result<()> {
    // plotters ke error ko io error mein.
    fn e(x: impl std::fmt::Debug) -> io::Error {
        io::Error::other(format!("{x:?}"))
    }
    let pts = || series.iter().flat_map(|s| s.1.iter());
    let x0 = pts().map(|p| p.0).fold(1.0f64, f64::min) - 0.01;
    let y0 = pts().map(|p| p.1).fold(f64::MAX, f64::min).max(1.0) * 0.8;
    let y1 = pts().map(|p| p.1).fold(1.0f64, f64::max) * 1.2;
    let out: PathBuf = out.to_path_buf();
    let root = SVGBackend::new(&out, (900, 560)).into_drawing_area();
    root.fill(&WHITE).map_err(e)?;
    let mut chart = ChartBuilder::on(&root)
        .caption(title, ("sans-serif", 20))
        .margin(12)
        .x_label_area_size(36)
        .y_label_area_size(70)
        .build_cartesian_2d(x0.max(0.0)..1.005f64, (y0..y1.max(y0 * 2.0)).log_scale())
        .map_err(e)?;
    chart
        .configure_mesh()
        .x_desc("recall@10")
        .y_desc("QPS (log)")
        .draw()
        .map_err(e)?;
    for (i, (name, points)) in series.iter().enumerate() {
        let color = Palette99::pick(i).to_rgba();
        chart
            .draw_series(LineSeries::new(
                points.iter().copied(),
                color.stroke_width(2),
            ))
            .map_err(e)?
            .label(name)
            .legend(move |(x, y)| {
                PathElement::new(vec![(x, y), (x + 20, y)], color.stroke_width(3))
            });
        chart
            .draw_series(points.iter().map(|&p| Circle::new(p, 3, color.filled())))
            .map_err(e)?;
    }
    chart
        .configure_series_labels()
        .border_style(BLACK)
        .background_style(WHITE.mix(0.8))
        .draw()
        .map_err(e)?;
    root.present().map_err(e)
}
