//! Resolving a stack of layers into one value per token, for one mode (ADR 0060).
//!
//! The resolver works in rounds. A round resolves every token, following references through the
//! whole stack and `below` references through the layers under the value that wrote them. A
//! value that names a token that doesn't exist, has the wrong kind or isn't finite is dropped
//! there and then, and the token takes its next value down. A cycle of references drops one value
//! on it and starts the next round. Every round that doesn't finish drops a value above the base,
//! so the rounds end.
//!
//! `{surface}` and `{surface+n}` read a step of the ladder of surfaces (ADR 0061), counted from
//! the step the stack is resolved on. The stack is resolved on step 0 first, and a token whose
//! value comes to depend on `{surface}` is surface-relative: it's resolved again on steps 1 to 4.
//! A ladder token may not depend on `{surface}`. A chain by which one does drops its topmost value
//! and starts the next round, as a cycle does, so no cycle runs through the ladder.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::token_map::TokenMap;
use super::value::{Failure, Lookup, Operand};
use super::{
    ColorToken, GenericFamily, Kind, Layer, Mode, Origin, Reason, Resolved, Theme, Token, Value,
    Warning, base,
};
use crate::{Color, DashPattern, Oklab, Weight};

/// What resolving a stack gives.
pub(super) struct Resolution {
    /// Every token's value.
    pub(super) table: TokenMap<Resolved>,
    /// Where each token's value came from.
    pub(super) origins: TokenMap<Origin>,
    /// The values dropped on the way.
    pub(super) warnings: Vec<Warning>,
    /// Each surface-relative token's values on steps 1 to 4. `table` holds its value on step 0.
    pub(super) raised: TokenMap<Vec<Resolved>>,
}

/// Resolves `layers` on the base for `mode`, skipping the values in `dropped` without a warning.
pub(super) fn resolve(layers: &[Layer], mode: Mode, dropped: Vec<(Origin, Token)>) -> Resolution {
    let base = base::values(mode);
    let ground = resolve_on(layers, mode, &base, 0, dropped);
    // The other steps drop what step 0 dropped. Nothing new can fail there: kinds and cycles
    // don't depend on the step, and step 0 found every chain from the ladder to `{surface}`.
    // Step 4 is under what stands on a track or a selected row of step 3.
    let mut steps = Vec::with_capacity(usize::from(Theme::TOP_STEP + 1));
    for step in 1..=Theme::TOP_STEP + 1 {
        steps.push(resolve_on(layers, mode, &base, step, ground.dropped.clone()).values);
    }
    let mut raised = TokenMap::new();
    for (token, ()) in ground.surface_relative.iter() {
        let mut values = Vec::with_capacity(steps.len());
        for step_values in &steps {
            if let Some(value) = step_values.get(token) {
                values.push(rounded(value.clone()));
            }
        }
        raised.insert(token, values);
    }
    Resolution {
        table: ground.values.map(rounded),
        origins: ground.origins,
        warnings: ground.warnings,
        raised,
    }
}

/// What resolving the stack on one step gives.
struct Outcome {
    values: TokenMap<Operand>,
    origins: TokenMap<Origin>,
    warnings: Vec<Warning>,
    dropped: Vec<(Origin, Token)>,
    /// The surface-relative tokens.
    surface_relative: TokenMap<()>,
}

/// Resolves `layers` on the base for `mode` on step `step` of the ladder, skipping the values in
/// `dropped`.
fn resolve_on(
    layers: &[Layer],
    mode: Mode,
    base: &TokenMap<Value>,
    step: u8,
    dropped: Vec<(Origin, Token)>,
) -> Outcome {
    // The values of the base alone, which a base value that fails on top of the layers falls
    // back to. Only a product that overflows can fail there, as every token's value has its
    // token's kind.
    let alone = Resolver::new(&[], mode, base, step).run();
    let mut resolver = Resolver::new(layers, mode, base, step);
    resolver.fallback = Some(&alone);
    resolver.dropped = dropped;
    resolver.run()
}

/// The state of one resolution: the stack, and what the rounds so far have found.
struct Resolver<'a> {
    layers: &'a [Layer],
    mode: Mode,
    /// The base's values for `mode`.
    base: &'a TokenMap<Value>,
    /// The values of the base alone, or `None` when resolving the base alone.
    fallback: Option<&'a Outcome>,
    /// The values dropped in every round so far, which later rounds skip. A value is dropped
    /// for every stack it's resolved on, the whole one and the shorter ones under `below`, since
    /// a value that fails on one fails or lies on the same cycle on the others. Kept in a list
    /// rather than a `BTreeSet` because broken tokens are rare and the extra B-tree instantiation
    /// adds ~3.5 KB to the lite `.wasm` (#527).
    dropped: Vec<(Origin, Token)>,
    warnings: Vec<Warning>,
    /// Where each token's value came from, on the whole stack, in this round.
    origins: TokenMap<Origin>,
    /// Each token resolved or being resolved in this round, at the number of layers it is
    /// resolved on, which is fewer than all of them under `below`: a map for each number from 0
    /// to all the layers.
    states: Vec<TokenMap<State>>,
    /// The values being evaluated, each waiting on the next.
    path: Vec<Pending>,
    /// The step of the ladder `{surface}` reads.
    step: u8,
    /// The surface-relative tokens on the whole stack, in this round.
    surface_relative: TokenMap<()>,
}

/// How far a token has got in this round.
#[derive(Clone)]
enum State {
    Resolving,
    Done(Found),
}

/// A token's resolved value, and what it depends on.
#[derive(Clone)]
struct Found {
    value: Operand,
    /// The topmost layer's value it depends on.
    blame: Option<Blame>,
    /// If it is surface-relative, the topmost value on a chain by which it reads `{surface}`.
    surface_chain: Option<Blame>,
}

/// The topmost layer's value a resolved value depends on, through any chain of references: the
/// value's own if a layer set it, or else the topmost of those it read. When a base value fails,
/// this is the layer whose value made it fail.
type Blame = (Origin, Token);

/// A value being evaluated.
struct Pending {
    height: usize,
    token: Token,
    origin: Origin,
}

/// A round found a cycle, or a ladder token that depends on `{surface}`, and has to start again
/// without this value on it.
struct Restart(Origin, Token, Reason);

/// Why a lookup stops a value's evaluation: the round has to start again, or the value refers to
/// `color.live` or `color.paper`, which only the other mark may.
enum Stop {
    Restart(Restart),
    HostOnly(String),
}

impl<'a> Resolver<'a> {
    fn new(layers: &'a [Layer], mode: Mode, base: &'a TokenMap<Value>, step: u8) -> Self {
        let mut states = Vec::with_capacity(layers.len() + 1);
        for _ in 0..=layers.len() {
            states.push(TokenMap::new());
        }
        Self {
            layers,
            mode,
            base,
            fallback: None,
            dropped: Vec::new(),
            warnings: Vec::new(),
            origins: TokenMap::new(),
            states,
            path: Vec::new(),
            step,
            surface_relative: TokenMap::new(),
        }
    }

    /// Resolves every token on the whole stack, in as many rounds as it takes.
    fn run(mut self) -> Outcome {
        loop {
            let height = self.layers.len();
            let mut values = TokenMap::new();
            let mut restart = None;
            for token in Token::all() {
                match self.token(height, token) {
                    Ok(found) => {
                        values.insert(token, found.value);
                    }
                    Err(err) => {
                        restart = Some(err);
                        break;
                    }
                }
            }
            match restart {
                None => {
                    return Outcome {
                        values,
                        origins: self.origins,
                        warnings: self.warnings,
                        dropped: self.dropped,
                        surface_relative: self.surface_relative,
                    };
                }
                Some(Restart(origin, token, reason)) => {
                    self.dropped.push((origin, token));
                    self.warn(origin, token, None, reason);
                }
            }
            for state in &mut self.states {
                *state = TokenMap::new();
            }
            self.path.clear();
            self.origins = TokenMap::new();
            self.surface_relative = TokenMap::new();
        }
    }

    /// The value of `token` on the bottom `height` layers, and what it depends on.
    fn token(&mut self, height: usize, token: Token) -> Result<Found, Restart> {
        match self.state(height, token) {
            Some(State::Done(done)) => return Ok(done.clone()),
            Some(State::Resolving) => return Err(self.break_cycle(height, token)),
            None => {}
        }
        self.set_state(height, token, State::Resolving);
        let (origin, found) = self.first_valid(height, token)?;
        self.set_state(height, token, State::Done(found.clone()));
        if height == self.layers.len() {
            self.origins.insert(token, origin);
            if found.surface_chain.is_some() {
                self.surface_relative.insert(token, ());
            }
        }
        Ok(found)
    }

    /// How far `token` on the bottom `height` layers has got in this round.
    fn state(&self, height: usize, token: Token) -> Option<&State> {
        self.states.get(height)?.get(token)
    }

    /// Notes how far `token` on the bottom `height` layers has got in this round.
    fn set_state(&mut self, height: usize, token: Token, state: State) {
        if let Some(states) = self.states.get_mut(height) {
            states.insert(token, state);
        }
    }

    /// The topmost value for `token` on the bottom `height` layers that resolves, dropping the
    /// ones above it that don't.
    fn first_valid(&mut self, height: usize, token: Token) -> Result<(Origin, Found), Restart> {
        for (origin, value) in self.candidates(height, token) {
            if self.dropped.contains(&(origin, token)) {
                continue;
            }
            if is_host_only(token) && !self.trusted(origin) {
                self.dropped.push((origin, token));
                self.warn(origin, token, None, Reason::Untrusted);
                continue;
            }
            self.path.push(Pending {
                height,
                token,
                origin,
            });
            let mut scope = Scope {
                resolver: self,
                height,
                token,
                origin,
                blame: None,
                surface_chain: None,
            };
            let result = value.evaluate(&mut scope);
            let (read, surface_chain) = (scope.blame, scope.surface_chain);
            self.path.pop();
            let blame = match origin {
                Origin::Layer { .. } => Some((origin, token)),
                Origin::Base => read,
            };
            let reason = match result.map(|operand| fit(token.kind(), operand)) {
                Ok(Ok(value)) => {
                    let found = Found {
                        value,
                        blame,
                        surface_chain,
                    };
                    return Ok((origin, found));
                }
                Ok(Err(reason)) => reason,
                Err(Failure::Lookup(Stop::Restart(restart))) => return Err(restart),
                Err(Failure::Lookup(Stop::HostOnly(name))) => Reason::HostOnly(name),
                Err(Failure::UnknownToken(name)) => Reason::UnknownToken(name),
                Err(Failure::WrongKind) => Reason::WrongKind,
                Err(Failure::BadCall(function)) => Reason::BadCall(function),
            };
            self.dropped.push((origin, token));
            self.warn(origin, token, read, reason);
        }
        let found = Found {
            value: self.fallback(token),
            blame: None,
            surface_chain: self
                .fallback
                .is_some_and(|alone| alone.surface_relative.contains(token))
                .then_some((Origin::Base, token)),
        };
        Ok((Origin::Base, found))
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
        if let Some(value) = self.base.get(token) {
            candidates.push((Origin::Base, value));
        }
        candidates
    }

    /// Whether the value from `origin` may set a host-only token: the base's, or a trusted
    /// layer's.
    fn trusted(&self, origin: Origin) -> bool {
        match origin {
            Origin::Base => true,
            Origin::Layer { index, .. } => {
                self.layers.get(index).is_some_and(|layer| layer.trusted)
            }
        }
    }

    /// The value the base alone gives `token`. The base's values are tested to resolve, so the
    /// base alone never needs the 0 of the token's kind.
    fn fallback(&self, token: Token) -> Operand {
        self.fallback
            .and_then(|alone| alone.values.get(token).cloned())
            .unwrap_or_else(|| zero(token.kind()))
    }

    /// The value to drop from the cycle that runs from `token` on `height` layers through the
    /// path back to it.
    fn break_cycle(&self, height: usize, token: Token) -> Restart {
        let start = self
            .path
            .iter()
            .rposition(|step| step.height == height && step.token == token)
            .unwrap_or(0);
        self.topmost_from(start, token, Reason::Cycle)
    }

    /// The value to drop from the chain by which a ladder token on the path comes to read
    /// `{surface}`, or `None` if no ladder token is being evaluated. The chain runs along the
    /// path from the ladder token, and from the path's end through values already resolved,
    /// whose topmost is `rest`.
    fn ladder_chain(&self, rest: Blame) -> Option<Restart> {
        let start = self.path.iter().rposition(|step| is_ladder(step.token))?;
        let (_, last) = rest;
        let Restart(origin, token, reason) =
            self.topmost_from(start, last, Reason::SurfaceInLadder);
        let (origin, token) = topmost((origin, token), rest);
        Some(Restart(origin, token, reason))
    }

    /// The topmost value among those on the path from `start`, or the base's value for `token`
    /// if the path is shorter.
    fn topmost_from(&self, start: usize, token: Token, reason: Reason) -> Restart {
        let mut best: Option<Blame> = None;
        for step in self.path.get(start..).unwrap_or_default() {
            let candidate = (step.origin, step.token);
            best = Some(match best {
                Some(current) => topmost(current, candidate),
                None => candidate,
            });
        }
        let (origin, token) = best.unwrap_or((Origin::Base, token));
        Restart(origin, token, reason)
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
    /// The token the value is for.
    token: Token,
    origin: Origin,
    /// The topmost layer's value among those read so far.
    blame: Option<Blame>,
    /// If anything read so far depends on `{surface}`, the topmost value on a chain by which it
    /// does.
    surface_chain: Option<Blame>,
}

impl Scope<'_, '_> {
    /// The surface `raise` steps above the one the stack is resolved on, at most step 4.
    fn surface(&mut self, raise: u8) -> Result<Operand, Failure<Stop>> {
        self.depend((self.origin, self.token))?;
        let step = self.resolver.step.saturating_add(raise);
        self.read(self.height, ColorToken::surface(step).into())
    }

    /// The value of `token` on the bottom `height` layers, noting what it depends on.
    fn read(&mut self, height: usize, token: Token) -> Result<Operand, Failure<Stop>> {
        let found = self
            .resolver
            .token(height, token)
            .map_err(|restart| Failure::Lookup(Stop::Restart(restart)))?;
        self.blame = self.blame.max(found.blame);
        if let Some(chain) = found.surface_chain {
            self.depend(topmost(chain, (self.origin, self.token)))?;
        }
        Ok(found.value)
    }

    /// Notes that the value depends on `{surface}` by a chain whose topmost value is `chain`,
    /// or restarts the round if a ladder token is being evaluated.
    fn depend(&mut self, chain: Blame) -> Result<(), Failure<Stop>> {
        if let Some(restart) = self.resolver.ladder_chain(chain) {
            return Err(Failure::Lookup(Stop::Restart(restart)));
        }
        self.surface_chain = Some(
            self.surface_chain
                .map_or(chain, |seen| topmost(seen, chain)),
        );
        Ok(())
    }
}

/// The value from the higher layer of `a` and `b`, where a value for one mode counts above the
/// same layer's value for both, and on a tie the one whose token's name comes last in byte order.
fn topmost(a: Blame, b: Blame) -> Blame {
    core::cmp::max_by_key(a, b, |(origin, token)| (*origin, token.name()))
}

impl Lookup for Scope<'_, '_> {
    type Error = Stop;

    fn token(&mut self, name: &str, below: bool) -> Result<Operand, Failure<Stop>> {
        if let (false, Some(raise)) = (below, surface_reference(name)) {
            return self.surface(raise);
        }
        let unknown = || Failure::UnknownToken(name.to_owned());
        let token = Token::from_name(name)
            .or_else(|| Token::from_old_name(name))
            .ok_or_else(unknown)?;
        if is_host_only(token) && !is_host_only(self.token) {
            return Err(Failure::Lookup(Stop::HostOnly(name.to_owned())));
        }
        let height = match (below, self.origin) {
            (false, Origin::Base | Origin::Layer { .. }) => self.height,
            (true, Origin::Layer { index, .. }) => index,
            // Nothing lies under the base, so a token below it doesn't exist.
            (true, Origin::Base) => return Err(unknown()),
        };
        self.read(height, token)
    }
}

/// How many steps above the current surface `name` reads: 0 for `surface`, and 1 to 4 for
/// `surface+1` to `surface+4`. `None` for any other name, which is a token's.
fn surface_reference(name: &str) -> Option<u8> {
    match name.strip_prefix("surface")? {
        "" => Some(0),
        "+1" => Some(1),
        "+2" => Some(2),
        "+3" => Some(3),
        "+4" => Some(4),
        _ => None,
    }
}

/// Whether `token` is a host-only colour, `color.live` or `color.paper`.
const fn is_host_only(token: Token) -> bool {
    match token {
        Token::Color(color) => color.is_host_only(),
        Token::Length(_)
        | Token::Motion(_)
        | Token::Knob(_)
        | Token::Font(_)
        | Token::Weight(_)
        | Token::Dash(_) => false,
    }
}

/// Whether `token` is a step of the ladder, which may not depend on `{surface}`.
const fn is_ladder(token: Token) -> bool {
    match token {
        Token::Color(color) => color.is_surface(),
        Token::Length(_)
        | Token::Motion(_)
        | Token::Knob(_)
        | Token::Font(_)
        | Token::Weight(_)
        | Token::Dash(_) => false,
    }
}

/// `operand` as a value of `kind`: a number counts as pixels for a length, as milliseconds for a
/// duration and as itself for a weight, lengths are at least 0, durations lie from 0 to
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
            Ok(Operand::Duration(millis.max(0.0).min(f64::from(u32::MAX))))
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

/// The kind of token `operand` is a value of.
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
        Kind::Weight => Operand::Weight(f64::from(super::REGULAR)),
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
        Operand::Font(families) => Resolved::Font(families.into()),
        Operand::Dash(pattern) => Resolved::Dash(pattern),
    }
}
