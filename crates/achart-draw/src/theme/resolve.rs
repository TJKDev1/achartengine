//! Resolving a stack of layers into one value per token, for one mode (ADR 0060).
//!
//! The resolver works in rounds. A round resolves every token, following references through the
//! whole stack and `below` references through the layers under the value that wrote them. A
//! value that names a token that doesn't exist, has the wrong kind or isn't finite is dropped
//! there and then, and the token takes its next value down. A cycle of references drops one value
//! on it and starts the next round. Every round that doesn't finish drops a value above the base,
//! so the rounds end.

use alloc::borrow::ToOwned;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;

use super::value::{Failure, Lookup, Operand};
use super::{
    GenericFamily, Kind, Layer, Mode, Origin, Reason, Resolved, Token, Value, Warning, base,
};
use crate::{Color, DashPattern, Oklab, Weight};

/// What resolving a stack gives.
pub(super) struct Resolution {
    /// Every token's value.
    pub(super) table: BTreeMap<Token, Resolved>,
    /// Where each token's value came from.
    pub(super) origins: BTreeMap<Token, Origin>,
    /// The values dropped on the way.
    pub(super) warnings: Vec<Warning>,
}

/// Resolves `layers` on the base for `mode`.
pub(super) fn resolve(layers: &[Layer], mode: Mode) -> Resolution {
    let base = base::values(mode);
    // The values of the base alone, which a base value that fails on top of the layers falls
    // back to. Only a product that overflows can fail there, as every token's value has its
    // token's kind.
    let alone = Resolver::new(&[], mode, &base, None).run().0;
    let (values, resolver) = Resolver::new(layers, mode, &base, Some(&alone)).run();
    Resolution {
        table: values
            .into_iter()
            .map(|(token, value)| (token, rounded(value)))
            .collect(),
        origins: resolver.origins,
        warnings: resolver.warnings,
    }
}

/// The state of one resolution: the stack, and what the rounds so far have found.
struct Resolver<'a> {
    layers: &'a [Layer],
    mode: Mode,
    /// The base's values for `mode`.
    base: &'a BTreeMap<Token, Value>,
    /// The values of the base alone, or `None` when resolving the base alone.
    fallback: Option<&'a BTreeMap<Token, Operand>>,
    /// The values dropped in every round so far, which later rounds skip. A value is dropped
    /// for every stack it's resolved on, the whole one and the shorter ones under `below`, since
    /// a value that fails on one fails or lies on the same cycle on the others.
    dropped: BTreeSet<(Origin, Token)>,
    warnings: Vec<Warning>,
    /// Where each token's value came from, on the whole stack, in this round.
    origins: BTreeMap<Token, Origin>,
    /// Each token resolved or being resolved in this round, by the number of layers it is
    /// resolved on, which is fewer than all of them under `below`.
    states: BTreeMap<(usize, Token), State>,
    /// The values being evaluated, each waiting on the next.
    path: Vec<Step>,
}

/// How far a token has got in this round.
#[derive(Clone)]
enum State {
    Resolving,
    Done(Operand, Option<Blame>),
}

/// The topmost layer's value a resolved value depends on, through any chain of references: the
/// value's own if a layer set it, or else the topmost of those it read. When a base value fails,
/// this is the layer whose value made it fail.
type Blame = (Origin, Token);

/// A value being evaluated.
struct Step {
    height: usize,
    token: Token,
    origin: Origin,
}

/// A round found a cycle and has to start again without this value on it.
struct Restart(Origin, Token);

impl<'a> Resolver<'a> {
    fn new(
        layers: &'a [Layer],
        mode: Mode,
        base: &'a BTreeMap<Token, Value>,
        fallback: Option<&'a BTreeMap<Token, Operand>>,
    ) -> Self {
        Self {
            layers,
            mode,
            base,
            fallback,
            dropped: BTreeSet::new(),
            warnings: Vec::new(),
            origins: BTreeMap::new(),
            states: BTreeMap::new(),
            path: Vec::new(),
        }
    }

    /// Resolves every token on the whole stack, in as many rounds as it takes.
    fn run(mut self) -> (BTreeMap<Token, Operand>, Self) {
        loop {
            self.states.clear();
            self.path.clear();
            self.origins.clear();
            let height = self.layers.len();
            let round: Result<BTreeMap<_, _>, Restart> = Token::all()
                .map(|token| Ok((token, self.token(height, token)?.0)))
                .collect();
            match round {
                Ok(values) => return (values, self),
                Err(Restart(origin, token)) => {
                    self.dropped.insert((origin, token));
                    self.warn(origin, token, None, Reason::Cycle);
                }
            }
        }
    }

    /// The value of `token` on the bottom `height` layers, and the layer's value it depends on.
    fn token(&mut self, height: usize, token: Token) -> Result<(Operand, Option<Blame>), Restart> {
        match self.states.get(&(height, token)) {
            Some(State::Done(value, blame)) => return Ok((value.clone(), *blame)),
            Some(State::Resolving) => return Err(self.break_cycle(height, token)),
            None => {}
        }
        self.states.insert((height, token), State::Resolving);
        let (origin, value, blame) = self.first_valid(height, token)?;
        self.states
            .insert((height, token), State::Done(value.clone(), blame));
        if height == self.layers.len() {
            self.origins.insert(token, origin);
        }
        Ok((value, blame))
    }

    /// The topmost value for `token` on the bottom `height` layers that resolves, dropping the
    /// ones above it that don't.
    fn first_valid(
        &mut self,
        height: usize,
        token: Token,
    ) -> Result<(Origin, Operand, Option<Blame>), Restart> {
        for (origin, value) in self.candidates(height, token) {
            if self.dropped.contains(&(origin, token)) {
                continue;
            }
            self.path.push(Step {
                height,
                token,
                origin,
            });
            let mut scope = Scope {
                resolver: self,
                height,
                origin,
                blame: None,
            };
            let result = value.evaluate(&mut scope);
            let read = scope.blame;
            self.path.pop();
            let blame = match origin {
                Origin::Layer { .. } => Some((origin, token)),
                Origin::Base => read,
            };
            let reason = match result.map(|operand| fit(token.kind(), operand)) {
                Ok(Ok(operand)) => return Ok((origin, operand, blame)),
                Ok(Err(reason)) => reason,
                Err(Failure::Lookup(restart)) => return Err(restart),
                Err(Failure::UnknownToken(name)) => Reason::UnknownToken(name),
                Err(Failure::WrongKind) => Reason::WrongKind,
                Err(Failure::BadCall(function)) => Reason::BadCall(function),
            };
            self.dropped.insert((origin, token));
            self.warn(origin, token, read, reason);
        }
        Ok((Origin::Base, self.fallback(token), None))
    }

    /// The values that may give `token` on the bottom `height` layers, topmost first: each
    /// layer's value for the mode, then its value for both modes, then the base's.
    fn candidates(&self, height: usize, token: Token) -> Vec<(Origin, &'a Value)> {
        let layers = self.layers.get(..height).unwrap_or(self.layers);
        let mut candidates = Vec::new();
        for (index, layer) in layers.iter().enumerate().rev() {
            if let Some(value) = layer.for_mode(self.mode).get(&token) {
                let mode = Some(self.mode);
                candidates.push((Origin::Layer { index, mode }, value));
            }
            if let Some(value) = layer.values.get(&token) {
                candidates.push((Origin::Layer { index, mode: None }, value));
            }
        }
        if let Some(value) = self.base.get(&token) {
            candidates.push((Origin::Base, value));
        }
        candidates
    }

    /// The value the base alone gives `token`. The base's values are tested to resolve, so the
    /// base alone never needs the 0 of the token's kind.
    fn fallback(&self, token: Token) -> Operand {
        self.fallback
            .and_then(|values| values.get(&token).cloned())
            .unwrap_or_else(|| zero(token.kind()))
    }

    /// The value to drop from the cycle that runs from `token` on `height` layers through the
    /// path back to it: the one from the topmost layer, where a value for one mode counts above
    /// the same layer's value for both, and on a tie the token whose name comes last in byte
    /// order.
    fn break_cycle(&self, height: usize, token: Token) -> Restart {
        let start = self
            .path
            .iter()
            .rposition(|step| step.height == height && step.token == token)
            .unwrap_or(0);
        self.path
            .get(start..)
            .unwrap_or_default()
            .iter()
            .map(|step| (step.origin, step.token))
            .max_by(|a, b| (a.0, a.1.name()).cmp(&(b.0, b.1.name())))
            .map_or(Restart(Origin::Base, token), |(origin, token)| {
                Restart(origin, token)
            })
    }

    /// Warns that the value `origin` gives `token` was dropped. A layer's value is reported as
    /// dropped. A base value fails only because of a layer's value it `read`, such as a knob that
    /// makes a product overflow, so its warning names that layer.
    fn warn(&mut self, origin: Origin, token: Token, read: Option<Blame>, reason: Reason) {
        let warning = match (origin, read) {
            (Origin::Layer { index, mode }, _) => Warning::Dropped {
                layer: index,
                mode,
                token,
                reason,
            },
            (Origin::Base, Some((Origin::Layer { index, mode }, set))) => Warning::BaseFailed {
                token,
                layer: index,
                mode,
                set,
                reason,
            },
            // A base value that fails without reading a layer's value would be a bug in the
            // base, which the tests rule out.
            (Origin::Base, Some((Origin::Base, _)) | None) => return,
        };
        self.warnings.push(warning);
    }
}

/// How a value being evaluated looks up the tokens it names: references on the stack the value
/// is resolved on, and `below` on the layers under the value's own.
struct Scope<'r, 'a> {
    resolver: &'r mut Resolver<'a>,
    height: usize,
    origin: Origin,
    /// The topmost layer's value among those read so far.
    blame: Option<Blame>,
}

impl Lookup for Scope<'_, '_> {
    type Error = Restart;

    fn token(&mut self, name: &str, below: bool) -> Result<Operand, Failure<Restart>> {
        let unknown = || Failure::UnknownToken(name.to_owned());
        let token = Token::from_name(name).ok_or_else(unknown)?;
        let height = match (below, self.origin) {
            (false, Origin::Base | Origin::Layer { .. }) => self.height,
            (true, Origin::Layer { index, .. }) => index,
            // Nothing lies under the base, so a token below it doesn't exist.
            (true, Origin::Base) => return Err(unknown()),
        };
        let (value, blame) = self
            .resolver
            .token(height, token)
            .map_err(Failure::Lookup)?;
        self.blame = self.blame.max(blame);
        Ok(value)
    }
}

/// `operand` as a value of `kind`: a number counts as pixels for a length, milliseconds for a
/// duration and a weight for a weight, lengths are at least 0, durations lie from 0 to
/// `u32::MAX`, and weights round to a hundred from 100 to 900.
fn fit(kind: Kind, operand: Operand) -> Result<Operand, Reason> {
    if !is_finite(&operand) {
        return Err(Reason::NotFinite);
    }
    match (kind, operand) {
        // Lengths are drawn in `f32`, where a larger one would be infinite.
        (Kind::Length, Operand::Length(pixels) | Operand::Number(pixels))
            if pixels > f64::from(f32::MAX) =>
        {
            Err(Reason::NotFinite)
        }
        (Kind::Length, Operand::Length(pixels) | Operand::Number(pixels)) => {
            Ok(Operand::Length(pixels.max(0.0)))
        }
        (Kind::Duration, Operand::Duration(millis) | Operand::Number(millis)) => {
            Ok(Operand::Duration(millis.clamp(0.0, f64::from(u32::MAX))))
        }
        (Kind::Weight, Operand::Weight(weight) | Operand::Number(weight)) => {
            Ok(Operand::Weight(rounded_weight(weight)))
        }
        (kind, operand) => {
            if kind_of(&operand) == kind {
                Ok(operand)
            } else {
                Err(Reason::WrongKind)
            }
        }
    }
}

/// Whether every number in `operand` is finite. Fonts and dashes are checked as they're built.
fn is_finite(operand: &Operand) -> bool {
    let numbers = match operand {
        Operand::Number(x) | Operand::Length(x) | Operand::Duration(x) | Operand::Weight(x) => {
            [*x, 0.0, 0.0, 0.0]
        }
        Operand::Color(c) => [c.lightness, c.a, c.b, c.alpha],
        Operand::Font(_) | Operand::Dash(_) => [0.0; 4],
    };
    numbers.iter().all(|number| number.is_finite())
}

/// The kind of token `operand` is a value of, counting a number as a number.
const fn kind_of(operand: &Operand) -> Kind {
    match operand {
        Operand::Number(_) => Kind::Number,
        Operand::Length(_) => Kind::Length,
        Operand::Duration(_) => Kind::Duration,
        Operand::Color(_) => Kind::Color,
        Operand::Weight(_) => Kind::Weight,
        Operand::Font(_) => Kind::Font,
        Operand::Dash(_) => Kind::Dash,
    }
}

/// `weight` rounded to a hundred from 100 to 900, as [`Weight::resolved`] rounds it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a weight too large for f32 becomes infinite, which rounds to 900"
)]
fn rounded_weight(weight: f64) -> f64 {
    f64::from(Weight::resolved(weight as f32))
}

/// The 0 of `kind`: a transparent colour, 0, regular `ui` text or a solid line.
fn zero(kind: Kind) -> Operand {
    match kind {
        Kind::Color => Operand::Color(Oklab {
            lightness: 0.0,
            a: 0.0,
            b: 0.0,
            alpha: 0.0,
        }),
        Kind::Length => Operand::Length(0.0),
        Kind::Duration => Operand::Duration(0.0),
        Kind::Number => Operand::Number(0.0),
        Kind::Font => Operand::Font(vec![GenericFamily::Ui.name().to_owned()]),
        Kind::Weight => Operand::Weight(400.0),
        Kind::Dash => Operand::Dash(DashPattern::SOLID),
    }
}

/// A resolved value, rounded for drawing: a colour to bytes, with halves up, and a duration to
/// whole milliseconds.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a duration lies from 0 to u32::MAX and is rounded, a weight is a hundred from 100 \
              to 900, and a length is drawn in f32"
)]
fn rounded(operand: Operand) -> Resolved {
    match operand {
        Operand::Color(color) => Resolved::Color(Color::from_oklab(color)),
        Operand::Length(pixels) => Resolved::Length(pixels as f32),
        Operand::Duration(millis) => Resolved::Duration(libm::round(millis) as u32),
        Operand::Number(number) => Resolved::Number(number),
        Operand::Weight(weight) => Resolved::Weight(weight as u16),
        Operand::Font(families) => Resolved::Font(families),
        Operand::Dash(pattern) => Resolved::Dash(pattern),
    }
}
