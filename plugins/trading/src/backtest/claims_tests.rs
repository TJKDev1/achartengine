//! Random orders against a second, plain reading of the rules on what a closing order may close:
//! that no order claims too much, and that none is refused or cut without a reason (ADR 0105).

use super::test_rows::{Answers, Open, quiet, run};
use crate::test_support::{Bar, TestOrder};
use achart_core::Rng;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// A row at `time` that is easy to judge: it opens, or closes with or without resting.
fn random_row(rng: &mut Rng, time: i64) -> TestOrder {
    let mut below = |n: u64| i64::try_from(rng.next_u64() % n).unwrap();
    let size = f64::from(i32::try_from(1 + below(8)).unwrap()) * 0.1;
    let sign = if below(3) == 0 { 1.0 } else { -1.0 };
    let closes = below(4) > 0;
    let rests = closes && below(3) > 0;
    TestOrder {
        closes: Some(closes),
        // None of these prices is ever reached.
        stop: (rests && below(2) == 0).then_some(100.0 + 50.0 * sign),
        limit: rests.then_some(100.0 - 50.0 * sign),
        until: rests.then(|| time + 10 * below(8)),
        ..TestOrder::market(time, size * if closes { sign } else { -sign })
    }
}

/// Whether the order of this open row, placed as one of `rows`, claims a part of the position in the
/// bar at `time`: it only closes, rests, and isn't over.
fn claims(open: &Open, rows: &[(bool, TestOrder)], time: i64) -> bool {
    let &(placed, _, is_strategys, _) = open;
    rows.iter().any(|&(strategy, row)| {
        let is_it = row.time == placed && strategy == is_strategys;
        is_it && row.closes == Some(true) && row.until.is_some_and(|until| until >= time)
    })
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// What the bar at `time` did with `row`, the only one taken in there, judged by what was `held` and
/// `open` before it.
fn judge(
    (strategy, row): (bool, TestOrder),
    held: f64,
    open: &[Open],
    rows: &[(bool, TestOrder)],
    (answers, time): (&Answers, i64),
) {
    let label: String = format!("{row:?} (strategy: {strategy}) of {held}, {open:?}");
    let quantity = row.quantity.unwrap();
    let claimed = |of_hand_only: bool| -> f64 {
        open.iter()
            .filter(|&open| claims(open, rows, time) && !(of_hand_only && open.2))
            .map(|open| open.3.abs())
            .sum()
    };
    let free = match (row.closes, row.until) {
        (Some(true), _) if quantity * held >= 0.0 => 0.0,
        (Some(true), None) if strategy => held.abs() - claimed(true),
        (Some(true), None) => held.abs(),
        (Some(true), Some(_)) => held.abs() - claimed(false),
        (Some(false) | None, _) => f64::INFINITY,
    };
    let told = if strategy {
        &answers.fills
    } else {
        &answers.hand_fills
    };
    let answer = told.iter().find(|answer| answer.1 == row.time).unwrap();
    let taken = answer.3.abs() + answer.5.abs();
    let expected = if free < 1e-9 || row.until.is_some_and(|until| until < time) {
        0.0
    } else {
        quantity.abs().min(free)
    };
    assert!(near(taken, expected), "{label}: {taken}, not {expected}");

    // What rested before it: cut only if less is held than is claimed, and then just to that.
    let after = answers.position.unwrap();
    let still_claimed: f64 = answers
        .open
        .iter()
        .filter(|&open| claims(open, rows, time))
        .map(|open| open.3.abs())
        .sum();
    let before: f64 = claimed(false) + if row.until.is_some() { taken } else { 0.0 };
    let before = if row.closes == Some(true) {
        before
    } else {
        claimed(false)
    };
    let fits = if after * held <= 0.0 {
        0.0
    } else {
        before.min(after.abs())
    };
    assert!(
        near(still_claimed, fits),
        "{label}: {still_claimed} claimed, not {fits}"
    );
}

#[test]
fn no_closing_order_is_refused_or_cut_without_a_reason() {
    for seed in 0..40 {
        let mut rng = Rng::new(seed + 7000);
        let mut bars: Vec<Bar> = [quiet(5)].into();
        let mut rows: Vec<(bool, TestOrder)> = Vec::new();
        let (mut held, mut open) = (0.0, Vec::new());
        for step in 1..40 {
            let time = step * 10;
            let row = (rng.next_u64().is_multiple_of(2), random_row(&mut rng, time));
            rows.push(row);
            bars.push(quiet(time + 5));
            let of = |strategy| -> Vec<TestOrder> {
                let own = rows.iter().filter(|row| row.0 == strategy);
                own.map(|row| row.1).collect()
            };
            let answers = run(&bars, &of(true), &of(false));
            judge(row, held, &open, &rows, (&answers, time + 5));
            held = answers.position.unwrap();
            open = answers.open;
        }
    }
}
