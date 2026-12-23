//! A series plugin: a [`Series`] behind the ABI's Bind, Feed and Draw series messages, with a
//! copy of each of its inputs (ADR 0065).

use achart_abi::{Request, Response};
use achart_core::{Change, Dataset};
use achart_series::Series;
use achart_view::Frame;

use crate::compute::{apply, decode_settings};

/// A series plugin's copy of each of its inputs, which Feed's changes keep up to date.
///
/// [`series_plugin!`](crate::series_plugin) keeps one for the exports. A plugin's tests can
/// make their own and pass it to [`answer_series`] with requests encoded with `achart-abi`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeriesInputs {
    /// One per input the last Bind declared, `None` until the input's first reset.
    copies: Vec<Option<Dataset>>,
}

impl SeriesInputs {
    /// Copies with nothing in them, before the first Bind.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The copy of input `input`, or `None` before its first reset.
    #[must_use]
    pub fn get(&self, input: usize) -> Option<&Dataset> {
        self.copies.get(input)?.as_ref()
    }
}

/// Answers an encoded request with `series` and its copies, as the `call` export of
/// [`series_plugin!`](crate::series_plugin) does, and returns the encoded response.
///
/// Bind calls [`Series::bind`] with the decoded settings and gets [`Response::Bound`]. Feed
/// applies the changes to the copies and gets [`Response::Fed`]. Draw series calls
/// [`Series::draw`] with the settings, the copies and the frame, and gets
/// [`Response::SeriesDrawn`]. A series' error gets [`Response::Error`] with its message, and so
/// does any other request, since a series has no node and no drawings.
#[must_use]
pub fn answer_series(series: &dyn Series, inputs: &mut SeriesInputs, request: &[u8]) -> Vec<u8> {
    let response = match Request::decode(request) {
        Ok(request) => answer(series, inputs, request).unwrap_or_else(Response::Error),
        Err(error) => Response::Error(format!("couldn't decode the request: {error}")),
    };
    // Encoding fails only for a list over 4 GiB, which wasm32 memory can't hold, so the empty
    // fallback never runs.
    response
        .encode()
        .or_else(|too_large| Response::Error(too_large.to_string()).encode())
        .unwrap_or_default()
}

fn answer(
    series: &dyn Series,
    inputs: &mut SeriesInputs,
    request: Request,
) -> Result<Response, String> {
    match request {
        Request::Bind { settings } => {
            let bound = series
                .bind(&decode_settings(&settings)?)
                .map_err(|error| error.to_string())?;
            // The host feeds a reset of every input whose schema changed, so the copies of
            // the inputs the series still reads can stay.
            inputs.copies.resize(bound.inputs.len(), None);
            Ok(Response::Bound(bound))
        }
        Request::Feed { inputs: changes } => feed(inputs, &changes).map(|()| Response::Fed),
        Request::DrawSeries { settings, frame } => draw(series, inputs, &settings, &frame),
        Request::Init { .. }
        | Request::Update { .. }
        | Request::OutputsFor { .. }
        | Request::Create { .. }
        | Request::Drag { .. }
        | Request::Draw { .. }
        | Request::InitCatalog { .. }
        | Request::InitPalette { .. }
        | Request::InitQuotes { .. } => {
            Err("a series plugin answers only Bind, Feed and Draw series".into())
        }
    }
}

/// Applies the changes on each input to its copy.
fn feed(inputs: &mut SeriesInputs, changes: &[Vec<Change>]) -> Result<(), String> {
    if changes.len() != inputs.copies.len() {
        return Err(format!(
            "the series reads {} inputs, but the Feed has changes for {}",
            inputs.copies.len(),
            changes.len()
        ));
    }
    for (input, (copy, changes)) in inputs.copies.iter_mut().zip(changes).enumerate() {
        for change in changes {
            apply(copy, change).map_err(|error| format!("input {input}: {error}"))?;
        }
    }
    Ok(())
}

fn draw(
    series: &dyn Series,
    inputs: &SeriesInputs,
    settings: &[u8],
    frame: &Frame,
) -> Result<Response, String> {
    let settings = decode_settings(settings)?;
    let copies = inputs
        .copies
        .iter()
        .enumerate()
        .map(|(input, copy)| {
            copy.as_ref()
                .ok_or_else(|| format!("input {input} has had no reset"))
        })
        .collect::<Result<Vec<&Dataset>, String>>()?;
    series
        .draw(&settings, &copies, frame)
        .map(Response::SeriesDrawn)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests;
