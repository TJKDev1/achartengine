#![expect(clippy::float_cmp, reason = "the values compared are exact in f32")]

use achart_abi::panel::{Cursor, Event, Handled, ThemeValues};
use achart_abi::shell::{
    Installed, InstalledCommand, Item, KeyboardTarget, MAX_SHELL_STATE_BYTES, PanelPlugin,
    ShellCommand, ShellInput, ShellRequest, ShellResponse, ShellViewed, WindowView, ZoneLabel,
};
use achart_core::WindowId;
use achart_draw::Rect;
use achart_draw::input::TextEvent;
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{FontToken, LengthToken, Lengths, WeightToken};
use achart_draw::{Font, Weight};

use super::{Shell, ShellPlugin};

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

/// A shell that keeps the text committed to it, the panels installed and the commands it ran,
/// and starts from the text it saved.
#[derive(Debug, Default)]
struct Notes {
    text: String,
    panels: Vec<String>,
    commands: Vec<String>,
}

impl Shell for Notes {
    fn installed(&mut self, installed: Installed) -> Result<(), String> {
        if installed.commands.is_empty() {
            return Err("no commands".into());
        }
        self.panels = installed.panels.into_iter().map(|p| p.plugin).collect();
        Ok(())
    }

    /// Fills the content area with the charts, and a drawing whose width is the medium gap and
    /// whose height is the measured width of the text, then the measurer's generation, the
    /// panels and the commands.
    fn view(
        &mut self,
        view: &WindowView,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<ShellViewed, String> {
        if view.width == 0.0 {
            return Err("no room".into());
        }
        let run = Run {
            content: &self.text,
            size: 12.0,
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        };
        let generation = f32::from(u8::try_from(measure.generation()).unwrap());
        let counts = |list: &Vec<String>| f32::from(u8::try_from(list.len()).unwrap());
        let mark = Rect {
            x: generation,
            y: counts(&self.panels),
            width: lengths.length(LengthToken::MediumSpace),
            height: measure.measure(&run).advance,
        };
        Ok(ShellViewed {
            items: vec![
                Item::Charts {
                    area: view.content,
                    chart: None,
                    legend: None,
                    header_width: None,
                    by_chart: Vec::new(),
                },
                Item::Drawing {
                    step: 1,
                    commands: Vec::new(),
                    regions: vec![mark, rect(counts(&self.commands), 0.0, 0.0, 0.0)],
                },
            ],
            text_area: None,
        })
    }

    fn input(
        &mut self,
        input: &ShellInput,
        lengths: &Lengths,
        _measure: &dyn Measure,
    ) -> Result<Handled, String> {
        let Event::Text(TextEvent::Commit(text)) = &input.event else {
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

    fn command(&mut self, command: &ShellCommand) -> Result<(), String> {
        if command.command == "fail" {
            return Err("asked to fail".into());
        }
        self.commands.push(command.command.clone());
        Ok(())
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        if self.text == "unsaved" {
            return Err("this one isn't saved".into());
        }
        Ok(self.text.as_bytes().to_vec())
    }
}

/// Starts from the text saved, and refuses a state that isn't UTF-8.
fn make(state: Option<&[u8]>) -> Result<Notes, String> {
    let text = match state {
        Some(bytes) => String::from_utf8(bytes.to_vec()).map_err(|error| error.to_string())?,
        None => String::new(),
    };
    Ok(Notes {
        text,
        ..Notes::default()
    })
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn plugin() -> ShellPlugin {
    ShellPlugin::new(make).with_measure(TwoPerByte)
}

/// Answers `request` through the encoded path, as the export does.
fn answer(plugin: &mut ShellPlugin, request: &ShellRequest) -> ShellResponse {
    ShellResponse::decode(&plugin.answer(&request.encode().unwrap())).unwrap()
}

fn started(state: Option<&[u8]>) -> ShellPlugin {
    let mut plugin = plugin();
    let start = ShellRequest::Start(state.map(<[u8]>::to_vec));
    assert_eq!(answer(&mut plugin, &start), ShellResponse::Done);
    plugin
}

fn window_view(width: f32) -> ShellRequest {
    ShellRequest::View(WindowView {
        window: WindowId(1),
        width,
        height: 50.0,
        content: rect(0.0, 10.0, width, 40.0),
        title_bar: None,
        charts: Vec::new(),
        panels: Vec::new(),
        active: None,
        hovered: None,
        keyboard: KeyboardTarget::Shell,
        zone: ZoneLabel::utc(),
    })
}

fn commit(text: &str) -> ShellRequest {
    ShellRequest::Input(ShellInput {
        window: WindowId(1),
        event: Event::Text(TextEvent::Commit(text.into())),
        chart: None,
    })
}

fn command(name: &str) -> ShellRequest {
    ShellRequest::Command(ShellCommand {
        command: name.into(),
        window: WindowId(1),
    })
}

fn installed(commands: usize) -> ShellRequest {
    let command = InstalledCommand {
        plugin: None,
        id: "app.save-as".into(),
        title: "Save as".into(),
        chords: Vec::new(),
        chord_labels: Vec::new(),
        menus: Vec::new(),
        on: None,
        availability: achart_abi::commands::Availability::Enabled,
    };
    ShellRequest::Installed(Installed {
        panels: vec![PanelPlugin {
            plugin: "test.panel".into(),
            name: "Clicks".into(),
        }],
        commands: vec![command; commands],
        ..Installed::default()
    })
}

/// The mark the shell draws in its View: its x, y, width and height.
fn mark(response: &ShellResponse) -> [f32; 4] {
    let ShellResponse::Viewed(viewed) = response else {
        panic!("{response:?}");
    };
    let Some(Item::Drawing { regions, .. }) = viewed.items.get(1) else {
        panic!("{viewed:?}");
    };
    let rect = regions.first().unwrap();
    [rect.x, rect.y, rect.width, rect.height]
}

/// How many commands the shell ran, as its View shows them.
fn commands_run(response: &ShellResponse) -> f32 {
    let ShellResponse::Viewed(viewed) = response else {
        panic!("{response:?}");
    };
    let Some(Item::Drawing { regions, .. }) = viewed.items.get(1) else {
        panic!("{viewed:?}");
    };
    regions.get(1).unwrap().x
}

fn error(response: &ShellResponse) -> &str {
    let ShellResponse::Error(message) = response else {
        panic!("{response:?}");
    };
    message
}

#[test]
fn every_message_but_theme_before_start_is_answered_with_an_error() {
    let mut plugin = plugin();
    for (request, name) in [
        (installed(1), "Installed"),
        (window_view(100.0), "View"),
        (commit("a"), "Input"),
        (command("a"), "Command"),
        (ShellRequest::Save, "Save"),
    ] {
        assert_eq!(
            answer(&mut plugin, &request),
            ShellResponse::Error(format!("{name} came before Start"))
        );
    }
    let theme = ShellRequest::Theme(ThemeValues::default());
    assert_eq!(answer(&mut plugin, &theme), ShellResponse::Done);
}

#[test]
fn start_builds_the_shell_from_its_saved_state() {
    let mut plugin = started(Some(b"abc"));
    assert_eq!(
        answer(&mut plugin, &ShellRequest::Save),
        ShellResponse::Saved(b"abc".to_vec())
    );
    let mut fresh = started(None);
    assert_eq!(
        answer(&mut fresh, &ShellRequest::Save),
        ShellResponse::Saved(Vec::new())
    );
}

#[test]
fn the_shell_keeps_its_state_between_messages() {
    let mut plugin = started(None);
    assert_eq!(
        answer(&mut plugin, &commit("ab")),
        ShellResponse::Handled(Handled {
            used: true,
            redraw: true,
            wake: false,
            cursor: Cursor::Text,
        })
    );
    let _handled = answer(&mut plugin, &commit("c"));
    // The base medium gap is 8, and "abc" measures 6 wide.
    assert_eq!(
        mark(&answer(&mut plugin, &window_view(100.0))),
        [0.0, 0.0, 8.0, 6.0]
    );
    assert_eq!(
        answer(&mut plugin, &ShellRequest::Save),
        ShellResponse::Saved(b"abc".to_vec())
    );
}

#[test]
fn a_start_again_drops_the_old_shell() {
    let mut plugin = started(None);
    let _handled = answer(&mut plugin, &commit("old"));
    let start = ShellRequest::Start(Some(b"new".to_vec()));
    assert_eq!(answer(&mut plugin, &start), ShellResponse::Done);
    assert_eq!(
        answer(&mut plugin, &ShellRequest::Save),
        ShellResponse::Saved(b"new".to_vec())
    );
}

#[test]
fn a_shell_that_fails_to_start_leaves_none() {
    let mut plugin = started(Some(b"kept"));
    let start = ShellRequest::Start(Some(vec![0xff]));
    assert!(
        error(&answer(&mut plugin, &start)).contains("utf-8"),
        "the shell's refusal comes back"
    );
    assert_eq!(
        answer(&mut plugin, &ShellRequest::Save),
        ShellResponse::Error("Save came before Start".into()),
        "the shell that ran before is gone too"
    );
}

#[test]
fn theme_keeps_the_lengths_and_moves_the_measurer_on() {
    let mut plugin = started(None);
    assert_eq!(plugin.lengths(), &Lengths::base());
    let theme = ShellRequest::Theme(ThemeValues {
        lengths: vec![(LengthToken::MediumSpace.name().into(), 12.0)],
        ..ThemeValues::default()
    });
    assert_eq!(answer(&mut plugin, &theme), ShellResponse::Done);
    assert_eq!(plugin.lengths().length(LengthToken::MediumSpace), 12.0);
    assert_eq!(
        mark(&answer(&mut plugin, &window_view(100.0))),
        [1.0, 0.0, 12.0, 0.0]
    );
    assert_eq!(answer(&mut plugin, &theme), ShellResponse::Done);
    assert_eq!(mark(&answer(&mut plugin, &window_view(100.0)))[0], 2.0);
}

#[test]
fn a_theme_before_start_holds_for_the_shell_it_starts() {
    let mut plugin = plugin();
    let theme = ShellRequest::Theme(ThemeValues {
        lengths: vec![(LengthToken::MediumSpace.name().into(), 12.0)],
        ..ThemeValues::default()
    });
    assert_eq!(answer(&mut plugin, &theme), ShellResponse::Done);
    let start = ShellRequest::Start(None);
    assert_eq!(answer(&mut plugin, &start), ShellResponse::Done);
    assert_eq!(
        mark(&answer(&mut plugin, &window_view(100.0))),
        [1.0, 0.0, 12.0, 0.0]
    );
}

#[test]
fn installed_reaches_the_shell_and_its_refusal_comes_back() {
    let mut plugin = started(None);
    assert_eq!(answer(&mut plugin, &installed(1)), ShellResponse::Done);
    assert_eq!(mark(&answer(&mut plugin, &window_view(100.0)))[1], 1.0);
    assert_eq!(
        answer(&mut plugin, &installed(0)),
        ShellResponse::Error("no commands".into())
    );
}

#[test]
fn view_lays_out_the_window_and_its_refusal_comes_back() {
    let mut plugin = started(None);
    let ShellResponse::Viewed(viewed) = answer(&mut plugin, &window_view(100.0)) else {
        panic!("a View is answered with the items");
    };
    assert_eq!(
        viewed.items.first(),
        Some(&Item::Charts {
            area: rect(0.0, 10.0, 100.0, 40.0),
            chart: None,
            legend: None,
            header_width: None,
            by_chart: Vec::new(),
        })
    );
    assert_eq!(
        answer(&mut plugin, &window_view(0.0)),
        ShellResponse::Error("no room".into())
    );
}

#[test]
fn input_that_asks_to_wake_is_answered_with_an_error() {
    let mut plugin = started(None);
    let theme = ShellRequest::Theme(ThemeValues {
        plugin_lengths: vec![("wake".into(), 1.0)],
        ..ThemeValues::default()
    });
    assert_eq!(answer(&mut plugin, &theme), ShellResponse::Done);
    assert_eq!(
        answer(&mut plugin, &commit("a")),
        ShellResponse::Error("a shell is no node, so it can't ask to be woken".into())
    );
    assert_eq!(
        answer(
            &mut plugin,
            &ShellRequest::Input(ShellInput {
                window: WindowId(1),
                event: Event::Text(TextEvent::FocusGained),
                chart: None,
            })
        ),
        ShellResponse::Error("only commits".into())
    );
}

#[test]
fn command_reaches_the_shell_and_its_refusal_comes_back() {
    let mut plugin = started(None);
    assert_eq!(answer(&mut plugin, &command("split")), ShellResponse::Done);
    assert_eq!(commands_run(&answer(&mut plugin, &window_view(100.0))), 1.0);
    assert_eq!(
        answer(&mut plugin, &command("fail")),
        ShellResponse::Error("asked to fail".into())
    );
}

#[test]
fn a_refused_save_comes_back_as_an_error() {
    let mut plugin = started(Some(b"unsaved"));
    assert_eq!(
        answer(&mut plugin, &ShellRequest::Save),
        ShellResponse::Error("this one isn't saved".into())
    );
}

#[test]
fn a_state_over_the_cap_is_answered_with_an_error_as_the_host_fails_it() {
    let longest = vec![b'a'; MAX_SHELL_STATE_BYTES];
    let mut plugin = started(Some(longest.as_slice()));
    assert_eq!(
        answer(&mut plugin, &ShellRequest::Save),
        ShellResponse::Saved(longest)
    );
    let mut plugin = started(Some(&vec![b'a'; MAX_SHELL_STATE_BYTES + 1]));
    assert_eq!(
        answer(&mut plugin, &ShellRequest::Save),
        ShellResponse::Error(format!(
            "the shell's state takes {} bytes, more than the {MAX_SHELL_STATE_BYTES} it may",
            MAX_SHELL_STATE_BYTES + 1
        ))
    );
}

#[test]
fn a_request_that_doesnt_decode_is_answered_with_an_error() {
    let mut plugin = started(None);
    let response = ShellResponse::decode(&plugin.answer(&[0x91, 0x63])).unwrap();
    assert!(
        error(&response).starts_with("couldn't decode the request: "),
        "{response:?}"
    );
}

#[test]
fn answer_shell_answers_without_the_encoding() {
    let mut plugin = plugin();
    assert_eq!(
        plugin.answer_shell(ShellRequest::Start(Some(b"x".to_vec()))),
        ShellResponse::Done
    );
    assert_eq!(
        plugin.answer_shell(ShellRequest::Save),
        ShellResponse::Saved(b"x".to_vec())
    );
}

#[test]
fn debug_says_whether_the_shell_started() {
    assert!(format!("{:?}", plugin()).contains("started: false"));
    assert!(format!("{:?}", started(None)).contains("started: true"));
}
