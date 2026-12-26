use super::*;

fn bars(n: i64) -> Vec<Bar> {
    (0..n).map(|ts| Bar::ohlcv(ts, 1.0, 1.0, 1.0, 1.0, 1.0)).collect()
}

/// A view is the range it names of the one series, a view of a view included, and shares it.
#[test]
fn a_slice_is_a_range_of_the_one_series() {
    let all = BarSeriesShared::from(bars(10));
    let part = all.slice(2..8).slice(1..4);
    assert_eq!(part.iter().map(|b| b.timestamp).collect::<Vec<_>>(), [3, 4, 5]);
    assert!(Arc::ptr_eq(&all.series, &part.series), "no bar copied");
}

/// The three ways a view is tagged: a series of its own in place, a view already tagged as it is, and a
/// view of a shared series copied once; each answers every bar tagged with the bare symbol it was handed.
#[test]
fn tagging_copies_only_a_shared_view_it_must_change() {
    let own = BarSeriesShared::from(bars(4));
    let before = own.as_ptr();
    let own = own.tagged("BTCUSDT");
    assert_eq!(own.as_ptr(), before, "a series of its own is tagged in place");
    assert!(own.iter().all(|b| b.symbol.as_deref() == Some("BTCUSDT")));

    let view = own.slice(1..3);
    let kept = view.clone().tagged("BTCUSDT");
    assert!(Arc::ptr_eq(&kept.series, &own.series), "a tagged view is kept as it is");

    let retagged = view.tagged("ETHUSDT");
    assert!(!Arc::ptr_eq(&retagged.series, &own.series), "a shared view is copied to be tagged");
    assert_eq!(retagged.len(), 2);
    assert!(retagged.iter().all(|b| b.symbol.as_deref() == Some("ETHUSDT")));
    assert!(own.iter().all(|b| b.symbol.as_deref() == Some("BTCUSDT")), "the shared one kept");
}

/// A trade-count series' closes ride its views (decision 0315): a slice answers its own range of them, and a shared
/// view copied to be tagged keeps them; a time series has none.
#[test]
fn a_count_series_closes_follow_every_view() {
    let all = BarSeriesShared::counted(bars(6), (0..6).map(|ts| ts * 10 + 5).collect());
    assert_eq!(all.closes(), Some(&[5, 15, 25, 35, 45, 55][..]));
    let part = all.slice(2..5).slice(1..3);
    assert_eq!(part.closes(), Some(&[35, 45][..]));
    let retagged = part.tagged("BTCUSDT");
    assert_eq!(retagged.len(), 2);
    assert_eq!(retagged.closes(), Some(&[35, 45][..]), "the copy keeps its closes");
    assert_eq!(BarSeriesShared::from(bars(3)).slice(1..2).closes(), None);
}

/// A view handed on as whole buffers: all of a series moves its own buffers out (no bar copied), a narrower view
/// copies exactly its bars and closes, once.
#[test]
fn into_buffers_moves_a_whole_view_and_copies_a_window() {
    let all = BarSeriesShared::counted(bars(6), (0..6).map(|ts| ts * 10 + 5).collect());
    let series = Arc::clone(&all.series);
    let (whole, closes) = all.clone().into_buffers();
    assert!(Arc::ptr_eq(&whole, &series), "the whole view's own buffer");
    assert!(Arc::ptr_eq(
        &closes.expect("a count view's closes"),
        all.closes.as_ref().expect("closes")
    ));

    let (window, closes) = all.slice(2..5).into_buffers();
    assert!(!Arc::ptr_eq(&window, &series), "a window is copied");
    assert_eq!(window.iter().map(|b| b.timestamp).collect::<Vec<_>>(), [2, 3, 4]);
    assert_eq!(closes.as_deref().map(Vec::as_slice), Some(&[25, 35, 45][..]));
    assert_eq!(BarSeriesShared::from(bars(3)).slice(1..2).into_buffers().1, None);
}
