//! 分割条换算：正常增量、夹到最小、放不下的等比压缩、极端 delta 不产生 NaN。

use docking_interaction::{double_click_fraction, drag_fraction};

fn assert_close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 1e-5,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn normal_delta_moves_fraction_by_delta_over_available() {
    // available = 800 - 8 = 792。
    let fraction = drag_fraction(0.5, 40.0, 800.0, 0.0, 0.0, 8.0);
    assert_close(fraction, 0.5 + 40.0 / 792.0);
}

#[test]
fn clamps_to_first_child_minimum() {
    let fraction = drag_fraction(0.5, -10_000.0, 800.0, 200.0, 100.0, 8.0);
    assert_close(fraction, 200.0 / 792.0);
}

#[test]
fn clamps_to_second_child_minimum() {
    let fraction = drag_fraction(0.5, 10_000.0, 800.0, 100.0, 200.0, 8.0);
    assert_close(fraction, 1.0 - 200.0 / 792.0);
}

#[test]
fn compresses_proportionally_when_minimums_do_not_fit() {
    let fraction = drag_fraction(0.2, 10.0, 300.0, 200.0, 200.0, 8.0);
    assert_close(fraction, 0.5);

    let asymmetric = drag_fraction(0.2, 10.0, 300.0, 300.0, 100.0, 8.0);
    assert_close(asymmetric, 0.75);
}

#[test]
fn zero_available_space_without_minimums_resets_to_half() {
    assert_close(drag_fraction(0.4, 10.0, 8.0, 0.0, 0.0, 8.0), 0.5);
    assert_close(drag_fraction(0.4, 10.0, 0.0, 0.0, 0.0, 8.0), 0.5);
    assert_close(drag_fraction(0.4, 10.0, -100.0, 0.0, 0.0, 8.0), 0.5);
}

#[test]
fn non_finite_inputs_never_produce_nan() {
    let nan_current = drag_fraction(f32::NAN, 0.0, 800.0, 0.0, 0.0, 8.0);
    assert!(nan_current.is_finite());
    assert_close(nan_current, 0.5);

    let nan_delta = drag_fraction(0.5, f32::NAN, 800.0, 0.0, 0.0, 8.0);
    assert!(nan_delta.is_finite());
    assert_close(nan_delta, 0.5);

    let positive_overflow = drag_fraction(0.5, f32::INFINITY, 800.0, 0.0, 0.0, 8.0);
    assert!(positive_overflow.is_finite());
    assert_close(positive_overflow, 1.0);

    let negative_overflow = drag_fraction(0.5, f32::NEG_INFINITY, 800.0, 0.0, 0.0, 8.0);
    assert!(negative_overflow.is_finite());
    assert_close(negative_overflow, 0.0);

    let huge = drag_fraction(0.5, f32::MAX, 800.0, 10.0, 10.0, 8.0);
    assert!(huge.is_finite());
    assert!((0.0..=1.0).contains(&huge));
}

#[test]
fn negative_minimums_are_treated_as_zero() {
    let fraction = drag_fraction(0.5, -10_000.0, 800.0, -50.0, -20.0, 8.0);
    assert_close(fraction, 0.0);
}

#[test]
fn double_click_resets_to_half() {
    assert_close(double_click_fraction(), 0.5);
    assert_close(docking_interaction::DOUBLE_CLICK_FRACTION, 0.5);
}
