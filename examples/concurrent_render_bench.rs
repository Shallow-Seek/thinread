//! Measure how long the pages of one screen take when they are requested
//! together, as after a jump, a zoom change or in spread view, with and
//! without the background text indexer running.
//!
//! cargo run --release --example concurrent_render_bench -- FILE [PAGES_PER_SCREEN]
use omapdf::{document::Document, raster::Rasterizer};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};

fn screens(doc: &Arc<Document>, per_screen: usize, width: u32) -> anyhow::Result<f64> {
    let renderer = Arc::new(Rasterizer::new());
    let count = doc.pages.len();
    let groups = (count / per_screen).min(8);
    let mut total = 0.;
    for group in 0..groups {
        // Spread the screens through the document, like jumps.
        let first = group * (count / groups.max(1));
        let start = Instant::now();
        let handles: Vec<_> = (first..first + per_screen)
            .map(|page| {
                let renderer = renderer.clone();
                let doc = doc.clone();
                std::thread::spawn(move || renderer.render(doc, page, width, false).map(|_| ()))
            })
            .collect();
        for handle in handles {
            handle.join().unwrap()?;
        }
        total += start.elapsed().as_secs_f64() * 1000.;
    }
    Ok(total / groups as f64)
}

fn main() -> anyhow::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .expect("PDF path required");
    let per_screen: usize = std::env::args().nth(2).map_or(Ok(4), |n| n.parse())?;
    let width = 1600;
    let doc = Arc::new(Document::open(&path)?);
    println!(
        "{}: {} pages, {per_screen} pages per screen at {width}px",
        doc.title,
        doc.pages.len()
    );
    println!(
        "  screen ready, mean:             {:7.1} ms",
        screens(&doc, per_screen, width)?
    );

    // A fresh copy opened the way the reader does, with no text indexed yet.
    let doc = Arc::new(Document::open_preview(&path, Default::default())?);
    let indexing = {
        let doc = doc.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            doc.ensure_all_text_until(&AtomicBool::new(false))
                .map(|()| start.elapsed().as_secs_f64() * 1000.)
        })
    };
    let busy = screens(&doc, per_screen, width)?;
    let indexed = indexing.join().unwrap()?;
    println!("  screen ready while indexing:    {busy:7.1} ms (indexing took {indexed:.0} ms)");
    Ok(())
}
