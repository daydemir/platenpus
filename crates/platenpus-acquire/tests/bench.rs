use platenpus_acquire::{SplitOptions, detect_regions};
use platenpus_fixtures::{Content, Print, render_sheet};
use std::time::{Duration, Instant};

const BUDGET: Duration = Duration::from_millis(2000);

#[test]
fn four_print_deskew_stays_under_the_bench_budget() {
    let prints = [
        Print {
            center: [380.0, 290.0],
            size: [320.0, 240.0],
            angle_deg: 12.0,
            content: Content::Stripes { period: 10.0 },
        },
        Print {
            center: [1040.0, 290.0],
            size: [320.0, 240.0],
            angle_deg: -9.0,
            content: Content::Stripes { period: 8.0 },
        },
        Print {
            center: [380.0, 760.0],
            size: [320.0, 240.0],
            angle_deg: 21.0,
            content: Content::Stripes { period: 12.0 },
        },
        Print {
            center: [1040.0, 760.0],
            size: [320.0, 240.0],
            angle_deg: -15.0,
            content: Content::Stripes { period: 6.0 },
        },
    ];
    let sheet = render_sheet(1400, 1000, &prints);
    let started = Instant::now();
    let regions = detect_regions(&sheet, None, &SplitOptions::default()).expect("detect");
    let elapsed = started.elapsed();
    assert_eq!(regions.len(), 4);
    assert!(
        elapsed < BUDGET,
        "deskew took {elapsed:?}, budget {BUDGET:?}"
    );
}
