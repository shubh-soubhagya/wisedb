//! Day 59: warm hone ke baad search sirf jawab wali `Vec` allocate karti hai (visited list aur heaps dobara use).
//! Alag test binary: global allocator poore binary ka hota hai.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use wisedb_model::{Hnsw, HnswOptions, HnswParams, Metric, Quantization};

thread_local! {
    // Sirf apne thread ke allocations gino (test harness ke doosre threads shor na karein).
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

// SAFETY: har call seedha `System` allocator ko jaati hai; hum sirf ek thread-local ginti badhate hain.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
        // SAFETY: caller ka `layout` waisa hi aage.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` isi allocator (yaani `System`) se aaya tha.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocations_for_100_searches(options: HnswOptions, metric: Metric, kind: Quantization) -> usize {
    let mut g = Hnsw::with_options(8, metric, HnswParams::default(), options).expect("new");
    let vector = |i: u64| -> Vec<f32> { (0..8).map(|d| ((i * 31 + d * 7) % 101) as f32).collect() };
    for i in 0..2_000 {
        g.insert(i, vector(i)).expect("insert");
    }
    g.quantize(kind, 2).expect("quantize");
    let queries: Vec<Vec<f32>> = (0..100).map(|i| vector(i * 13 + 5)).collect();
    let run = || {
        for q in &queries {
            assert_eq!(g.search(q, 10, 80, None).expect("search").len(), 10);
        }
    };
    run(); // warm-up: buffers apni size tak badh jaate hain
    let before = ALLOCS.with(Cell::get);
    run();
    ALLOCS.with(Cell::get) - before
}

#[test]
fn warm_search_allocates_only_the_result() {
    for metric in [Metric::L2, Metric::Cosine] {
        for kind in [
            Quantization::None,
            Quantization::Sq8,
            Quantization::Pq,
            Quantization::Binary,
        ] {
            assert_eq!(
                allocations_for_100_searches(HnswOptions::default(), metric, kind),
                100,
                "{metric:?} {kind:?}"
            );
        }
    }
    // Pool ke bina (purana raasta) har search kai allocations karti hai: counter sach mein ginta hai.
    assert!(
        allocations_for_100_searches(HnswOptions::legacy(), Metric::L2, Quantization::None) > 300
    );
}
