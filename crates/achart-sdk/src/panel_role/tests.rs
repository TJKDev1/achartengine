#![expect(clippy::float_cmp, reason = "the values compared are exact in f32")]

use achart_abi::panel::{
    AppData, Cursor, Event, Handled, PanelRequest, PanelResponse, ThemeValues, View, Viewed,
};
use achart_abi::{
    Request, Response, Settings, SettingsCodec, encode_init, encode_init_catalog,
    encode_init_palette,
};
use achart_core::{Change, Context, Input, Node, NodeError, Rng, Schema, Timestamp};
use achart_draw::input::TextEvent;
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{FontToken, LengthToken, Lengths, WeightToken};
use achart_draw::{Font, Weight};
use achart_view::{Frame, LinearScale, Span, TimeScale, XScale, YScale};

use super::{Panel, PanelPlugin};

/// Gives every run an advance of twice its length in bytes.
struct TwoPerByte;

impl Measure for TwoPerByte {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        Metrics {
            advance: f32::from(u16::try_from(run.content.len()).unwrap()) * 2.0,
            ..Metrics::default()
        }
    }
}

/// A panel with no ports that counts its updates and the text committed to it, and titles its
/// view with the medium gap and the measured width of that text.
#[derive(Debug, Default)]
struct Note {
    text: String,
    updates: u32,
}

impl Node for Note {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.updates += 1;
        Ok(Vec::new())
    }
}

impl Panel for Note {
    fn view(
        &mut self,
        view: &View,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<Viewed, String> {
        if !view.focused {
            return Err("not focused".into());
        }
        let run = Run {
            content: &self.text,
            size: 12.0,
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        };
        let gap = lengths.length(LengthToken::MediumSpace);
        let width = measure.measure(&run).advance;
        Ok(Viewed {
            title: format!("{gap} {width} {} {}", self.updates, measure.generation()),
            ..Viewed::default()
        })
    }

    fn input(
        &mut self,
        event: &Event,
        lengths: &Lengths,
        _measure: &dyn Measure,
    ) -> Result<Handled, String> {
        let Event::Text(TextEvent::Commit(text)) = event else {
            return Err("only commits".into());
        };
        self.text.push_str(text);
        Ok(Handled {
            used: true,
            redraw: true,
            wake: lengths.plugin_length("wake").is_some(),
            cursor: Cursor::Text,
        })
    }

    fn app_data(&mut self, data: &AppData) -> Result<(), String> {
        self.text = String::from_utf8(data.data.clone()).map_err(|_error| "not text")?;
        Ok(())
    }
}

fn make(settings: &Settings) -> Result<Note, String> {
    if settings.get("no").is_some() {
        return Err("the settings say no".into());
    }
    Ok(Note::default())
}

fn answer(plugin: &mut PanelPlugin, request: &PanelRequest) -> PanelResponse {
    PanelResponse::decode(&plugin.answer(&request.encode().unwrap())).unwrap()
}

fn initialized() -> PanelPlugin {
    let mut plugin = PanelPlugin::new(make).with_measure(TwoPerByte);
    let init = encode_init(&Settings::new().encode().unwrap(), None).unwrap();
    let ports = Response::decode(&plugin.answer(&init)).unwrap();
    assert_eq!(
        ports,
        Response::Ports {
            inputs: Vec::new(),
            outputs: Vec::new(),
            optional_inputs: Vec::new(),
        }
    );
    plugin
}

fn view() -> PanelRequest {
    PanelRequest::View(View {
        width: 100.0,
        height: 50.0,
        step: 0,
        focused: true,
    })
}

fn commit(text: &str) -> PanelRequest {
    PanelRequest::Input(Event::Text(TextEvent::Commit(text.into())))
}

fn title(response: PanelResponse) -> String {
    let PanelResponse::Viewed(viewed) = response else {
        panic!("{response:?}");
    };
    viewed.title
}

#[test]
fn a_view_gets_the_theme_and_measures_through_the_measurer() {
    let mut plugin = initialized();
    assert_eq!(
        title(answer(&mut plugin, &view())),
        "8 0 0 0",
        "the base gap"
    );
    let theme = ThemeValues {
        lengths: vec![
            (LengthToken::MediumSpace.name().into(), 6.5),
            ("space.unknown".into(), 1.0),
        ],
        ..ThemeValues::default()
    };
    assert_eq!(
        answer(&mut plugin, &PanelRequest::Theme(theme)),
        PanelResponse::Done
    );
    assert_eq!(plugin.lengths().length(LengthToken::MediumSpace), 6.5);
    assert_eq!(
        answer(&mut plugin, &commit("abc")),
        PanelResponse::Handled(Handled {
            used: true,
            redraw: true,
            wake: false,
            cursor: Cursor::Text,
        })
    );
    assert_eq!(
        title(answer(&mut plugin, &view())),
        "6.5 6 0 1",
        "the measurer's generation moved on with the Theme"
    );
    answer(&mut plugin, &PanelRequest::Theme(ThemeValues::default()));
    assert_eq!(
        title(answer(&mut plugin, &view())),
        "8 6 0 2",
        "and with every Theme, whatever it holds"
    );
}

#[test]
fn an_input_gets_the_theme_too() {
    let mut plugin = initialized();
    let theme = ThemeValues {
        plugin_lengths: vec![("wake".into(), 1.0)],
        ..ThemeValues::default()
    };
    assert_eq!(
        answer(&mut plugin, &PanelRequest::Theme(theme)),
        PanelResponse::Done
    );
    let PanelResponse::Handled(handled) = answer(&mut plugin, &commit("x")) else {
        panic!("an input is handled");
    };
    assert!(handled.wake, "the plugin's length reached the input");
}

#[test]
fn the_panels_errors_and_the_compute_messages_cross_as_for_a_node() {
    let mut plugin = initialized();
    let unfocused = PanelRequest::View(View {
        focused: false,
        width: 1.0,
        height: 1.0,
        step: 0,
    });
    assert_eq!(
        answer(&mut plugin, &unfocused),
        PanelResponse::Error("not focused".into())
    );
    let gained = PanelRequest::Input(Event::Text(TextEvent::FocusGained));
    assert_eq!(
        answer(&mut plugin, &gained),
        PanelResponse::Error("only commits".into())
    );
    let mut rng = Rng::new(3);
    let update =
        achart_abi::encode_update(&mut Context::new(Timestamp(1), &mut rng, true), &[], &[])
            .unwrap();
    let Response::Changes { outputs, .. } = Response::decode(&plugin.answer(&update)).unwrap()
    else {
        panic!("an update gets changes");
    };
    assert!(outputs.is_empty());
    assert_eq!(
        title(answer(&mut plugin, &view())),
        "8 0 1 0",
        "the node is the panel"
    );
}

#[test]
fn a_view_or_an_input_before_init_is_refused() {
    let mut plugin = PanelPlugin::new(make);
    assert_eq!(
        answer(&mut plugin, &view()),
        PanelResponse::Error("View came before Init".into())
    );
    assert_eq!(
        answer(&mut plugin, &commit("x")),
        PanelResponse::Error("Input came before Init".into())
    );
    let refused = encode_init(&Settings::new().with("no", true).encode().unwrap(), None).unwrap();
    assert_eq!(
        Response::decode(&plugin.answer(&refused)).unwrap(),
        Response::Error("the settings say no".into())
    );
}

#[test]
fn a_panel_answers_no_other_role_and_has_no_catalog() {
    let mut plugin = initialized();
    let catalog = encode_init_catalog(&[0x80]).unwrap();
    assert_eq!(
        Response::decode(&plugin.answer(&catalog)).unwrap(),
        Response::Error("the plugin has no catalog".into())
    );
    let palette = encode_init_palette(&[0x80]).unwrap();
    assert_eq!(
        Response::decode(&plugin.answer(&palette)).unwrap(),
        Response::Error("the plugin has no palette provider".into()),
        "no palette provider"
    );
    let bind = Request::Bind {
        settings: Vec::new(),
    };
    assert_eq!(
        Response::decode(&plugin.answer(&bind.encode().unwrap())).unwrap(),
        Response::Error("a panel plugin doesn't answer the series messages".into())
    );
    let create = achart_abi::encode_create(
        achart_draw::Point::new(0.0, 0.0),
        &Frame {
            x: XScale::Time(
                TimeScale::new(Timestamp(0), Timestamp(10), Span::new(0.0, 100.0)).unwrap(),
            ),
            y: YScale::Linear(LinearScale::new(Span::new(0.0, 1.0), Span::new(10.0, 0.0)).unwrap()),
        },
    )
    .unwrap();
    assert_eq!(
        Response::decode(&plugin.answer(&create)).unwrap(),
        Response::Error("a panel plugin doesn't answer the tool messages".into())
    );
    assert!(
        matches!(
            Response::decode(&plugin.answer(&[0x91, 99])).unwrap(),
            Response::Error(message) if message.starts_with("couldn't decode the request")
        ),
        "a request that doesn't decode"
    );
    // A View of three fields is a panel request that doesn't decode, answered as a panel's.
    assert!(
        matches!(
            PanelResponse::decode(&plugin.answer(&[0x93, 10, 0x90, 0])).unwrap(),
            PanelResponse::Error(message) if message.starts_with("couldn't decode the request")
        ),
        "a panel request that doesn't decode"
    );
}

#[test]
fn natively_the_host_measures_nothing() {
    let mut plugin = PanelPlugin::new(make);
    let init = encode_init(&Settings::new().encode().unwrap(), None).unwrap();
    let _ports = plugin.answer(&init);
    assert_eq!(
        answer(&mut plugin, &commit("abc")),
        answer(&mut initialized(), &commit("abc"))
    );
    assert_eq!(
        title(answer(&mut plugin, &view())),
        "8 0 0 0",
        "the host's measurer gives nothing without a host"
    );
}

#[test]
fn a_plugin_shows_its_panel_its_inputs_and_its_lengths() {
    let plugin = initialized();
    let shown = format!("{plugin:?}");
    assert!(
        shown.starts_with(
            "PanelPlugin { state: NodeState { node: Some(Note { text: \"\", updates: 0 }), \
             inputs: [], .. }, lengths: Lengths {"
        ),
        "{shown}"
    );
    assert!(shown.ends_with(", .. }"), "{shown}");
}

#[test]
fn app_data_reaches_the_panel_and_its_error_the_host() {
    let request = |data: &[u8]| {
        PanelRequest::AppData(AppData {
            name: "test.text.1".into(),
            data: data.to_vec(),
        })
    };
    let mut plugin = PanelPlugin::new(make).with_measure(TwoPerByte);
    assert_eq!(
        answer(&mut plugin, &request(b"")),
        PanelResponse::Error("App data came before Init".into())
    );
    let mut plugin = initialized();
    let width = |plugin: &mut PanelPlugin| {
        let view = PanelRequest::View(View {
            width: 100.0,
            height: 50.0,
            step: 0,
            focused: true,
        });
        let PanelResponse::Viewed(viewed) = answer(plugin, &view) else {
            panic!("a view");
        };
        viewed.title.split(' ').nth(1).unwrap().to_owned()
    };
    assert_eq!(answer(&mut plugin, &request(b"four")), PanelResponse::Done);
    assert_eq!(width(&mut plugin), "8", "the panel draws the text");
    assert_eq!(
        answer(&mut plugin, &request(&[0xff])),
        PanelResponse::Error("not text".into())
    );
    assert_eq!(width(&mut plugin), "8", "it keeps what it had");
}
