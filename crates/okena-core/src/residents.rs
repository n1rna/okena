//! Residents: the few long-lived agents a machine keeps one of each, known by
//! a name ("Jeff", "Gholam") rather than by the work they are on.
//!
//! The orchestrator is the built-in one ([`ORCHESTRATOR_ID`]); the rest are
//! configured in `settings.automations.residents`. Clients are sent the list
//! as [`ApiResident`] (`StateResponse::residents`) whether or not a resident
//! runs, find its session by [`crate::harness::AgentPurpose::resident_id`],
//! and draw it as a face in a row above the sidebar's lists instead of as a
//! card in them. See `docs/reference/residents.md`.
//!
//! The face is drawn here, as SVG text, so the desktop and the web draw the
//! same one: [`face_svg`].

use serde::{Deserialize, Serialize};

use crate::agent_activity::AgentActivity;

/// The id of the built-in resident: this machine's orchestrator.
pub const ORCHESTRATOR_ID: &str = "orchestrator";

/// The orchestrator's colour unless its resident entry gives another: the
/// magenta its badge has always had.
pub const ORCHESTRATOR_COLOR: &str = "#c678dd";

/// The residents `state`'s daemon has: its `residents`, or, from a daemon
/// that predates residents, its orchestrator while that is enabled, so the
/// orchestrator's session is still drawn by a face and not lost from view.
pub fn of_state(state: &crate::api::StateResponse) -> Vec<ApiResident> {
    if state.residents.is_empty() && state.orchestrator_enabled {
        return vec![ApiResident {
            id: ORCHESTRATOR_ID.to_string(),
            name: "Orchestrator".to_string(),
            role: "Orchestrator".to_string(),
            color: ORCHESTRATOR_COLOR.to_string(),
            shape: Shape::default(),
        }];
    }
    state.residents.clone()
}

/// Colours a resident without one of its own is given, picked by its id so
/// it keeps the same one.
pub const PALETTE: [&str; 6] = [
    "#56b6c2", "#e5c07b", "#98c379", "#61afef", "#d19a66", "#e06c75",
];

/// One resident as clients are sent it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiResident {
    /// Stable id: what its session's purpose names, and what
    /// `ActionRequest::ResidentOpen` takes.
    pub id: String,
    /// What it is called, always: its session's title never replaces it.
    pub name: String,
    /// A few words on what it does ("Butler", "Admin work").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    /// Its face's colour, `#rrggbb`.
    pub color: String,
    /// Its face's outline. Left out for a blob, as every daemon from before
    /// shapes does.
    #[serde(default, skip_serializing_if = "Shape::is_default")]
    pub shape: Shape,
}

/// The outline of a resident's face. Written by its [`Shape::id`]; a name this
/// build does not know is read as a blob, not as an error.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Shape {
    #[default]
    Blob,
    Square,
    Hexagon,
    Drop,
    Cat,
    Ghost,
}

impl Shape {
    pub const ALL: [Shape; 6] = [
        Shape::Blob,
        Shape::Square,
        Shape::Hexagon,
        Shape::Drop,
        Shape::Cat,
        Shape::Ghost,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Shape::Blob => "blob",
            Shape::Square => "square",
            Shape::Hexagon => "hexagon",
            Shape::Drop => "drop",
            Shape::Cat => "cat",
            Shape::Ghost => "ghost",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Shape::Blob => "Blob",
            Shape::Square => "Square",
            Shape::Hexagon => "Hexagon",
            Shape::Drop => "Drop",
            Shape::Cat => "Cat",
            Shape::Ghost => "Ghost",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Shape::default()
    }

    /// The outline as SVG path data in the face's 40×40 units. Each leaves
    /// room for the eyes (from y 14) and the cheeks (x 8 to 32).
    const fn outline(self) -> &'static str {
        match self {
            Shape::Blob => {
                "M20 3 C30.5 3 37 9.5 37 20.5 C37 31 30.5 37 20 37 C9 37 3 31.5 3 21 C3 10 9.5 3 20 3 Z"
            }
            Shape::Square => {
                "M11 4 H29 Q36 4 36 11 V29 Q36 36 29 36 H11 Q4 36 4 29 V11 Q4 4 11 4 Z"
            }
            Shape::Hexagon => {
                "M17.5 3.2 Q20 2 22.5 3.2 L34 9.8 Q36.5 11.3 36.5 14 V26 Q36.5 28.7 34 30.2 L22.5 36.8 Q20 38 17.5 36.8 L6 30.2 Q3.5 28.7 3.5 26 V14 Q3.5 11.3 6 9.8 Z"
            }
            Shape::Drop => {
                "M20 1.5 C23 8 36.5 13 36.5 24 C36.5 32 29.5 37.5 20 37.5 C10.5 37.5 3.5 32 3.5 24 C3.5 13 17 8 20 1.5 Z"
            }
            Shape::Cat => {
                "M6 3 L14 7.5 Q20 6 26 7.5 L34 3 Q37 12 37 21.5 C37 31.5 30.5 37 20 37 C9.5 37 3 31.5 3 21.5 Q3 12 6 3 Z"
            }
            Shape::Ghost => {
                "M20 3 C30 3 36 10 36 20 V37 L30.7 33 L25.3 37 L20 33 L14.7 37 L9.3 33 L4 37 V20 C4 10 10 3 20 3 Z"
            }
        }
    }
}

impl From<String> for Shape {
    fn from(id: String) -> Self {
        Shape::ALL
            .into_iter()
            .find(|s| s.id() == id)
            .unwrap_or_default()
    }
}

impl From<Shape> for String {
    fn from(shape: Shape) -> Self {
        shape.id().to_string()
    }
}

/// The colour a resident is drawn in: `configured` when it is a `#rrggbb`
/// colour, else one of [`PALETTE`] picked by `id`.
pub fn resident_color(id: &str, configured: Option<&str>) -> String {
    if let Some(c) = configured.map(str::trim).filter(|c| is_hex_color(c)) {
        return c.to_ascii_lowercase();
    }
    if id == ORCHESTRATOR_ID {
        return ORCHESTRATOR_COLOR.to_string();
    }
    let hash = id
        .bytes()
        .fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize));
    PALETTE[hash % PALETTE.len()].to_string()
}

/// Whether `s` is a `#rrggbb` colour.
pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// How a resident's face looks: what its session is doing, in four.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mood {
    /// Running and quiet.
    Idle,
    /// Busy.
    Working,
    /// Wants you: a question, a review, blocked.
    Attention,
    /// No session, or its agent is not running.
    Stopped,
}

impl Mood {
    /// The mood of a resident whose session is doing `activity`; `None` when
    /// it has no open session.
    pub fn of(activity: Option<AgentActivity>, has_session: bool) -> Self {
        if !has_session {
            return Mood::Stopped;
        }
        match activity {
            Some(AgentActivity::Working) => Mood::Working,
            Some(AgentActivity::Stopped) => Mood::Stopped,
            Some(a) if a.wants_attention() => Mood::Attention,
            _ => Mood::Idle,
        }
    }

    /// The word shown for it.
    pub const fn label(self) -> &'static str {
        match self {
            Mood::Idle => "idle",
            Mood::Working => "working",
            Mood::Attention => "needs you",
            Mood::Stopped => "not running",
        }
    }
}

/// The resident's face as a standalone SVG document, 40×40 user units:
/// `shape` in `color` (a `#rrggbb`; anything else draws grey) with eyes and a
/// mouth that show `mood`. A stopped one is drawn grey with its eyes shut.
pub fn face_svg(shape: Shape, color: &str, mood: Mood) -> String {
    let body = if mood == Mood::Stopped {
        grey(color)
    } else if is_hex_color(color) {
        color.to_string()
    } else {
        "#8b8e98".to_string()
    };
    let ink = "#1b1b1f";
    let ey = 19.0_f32;
    let my = 26.0_f32;
    let mut s = String::with_capacity(900);
    s.push_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40" width="40" height="40">"#,
    );
    s.push_str(&format!(
        r#"<path d="{}" fill="{body}"/>"#,
        shape.outline()
    ));
    if mood != Mood::Stopped {
        s.push_str(
            r##"<ellipse cx="10.5" cy="25.5" rx="2.4" ry="1.5" fill="#ffffff" fill-opacity="0.28"/><ellipse cx="29.5" cy="25.5" rx="2.4" ry="1.5" fill="#ffffff" fill-opacity="0.28"/>"##,
        );
    }
    match mood {
        Mood::Stopped => {
            for x in [15.0_f32, 25.0] {
                s.push_str(&format!(
                    r#"<path d="M{} {ey} Q{x} {} {} {ey}" fill="none" stroke="{ink}" stroke-width="1.6" stroke-linecap="round"/>"#,
                    x - 2.5,
                    ey + 2.0,
                    x + 2.5,
                ));
            }
        }
        _ => {
            let (white, pupil) = if mood == Mood::Attention {
                (5.0, 1.7)
            } else {
                (4.2, 2.0)
            };
            // Working: glancing down and aside, at what it is doing.
            let d = if mood == Mood::Working { 1.3 } else { 0.0 };
            for x in [15.0_f32, 25.0] {
                s.push_str(&format!(
                    r##"<circle cx="{x}" cy="{ey}" r="{white}" fill="#ffffff"/><circle cx="{}" cy="{}" r="{pupil}" fill="{ink}"/>"##,
                    x + d,
                    ey + d,
                ));
            }
        }
    }
    let mouth = match mood {
        Mood::Idle => format!("M16 {my} Q20 {} 24 {my}", my + 3.5),
        Mood::Working => format!("M17 {} L23 {}", my + 1.0, my + 1.0),
        Mood::Attention => format!(
            "M18.4 {} a1.6 1.9 0 1 0 3.2 0 a1.6 1.9 0 1 0 -3.2 0",
            my + 0.8
        ),
        Mood::Stopped => format!("M17.5 {} Q20 {} 22.5 {}", my + 1.0, my + 2.0, my + 1.0),
    };
    s.push_str(&format!(
        r#"<path d="{mouth}" fill="none" stroke="{ink}" stroke-width="1.6" stroke-linecap="round"/>"#
    ));
    s.push_str("</svg>");
    s
}

/// `color` as a grey of the same lightness, dimmed: a stopped resident.
fn grey(color: &str) -> String {
    let rgb = if is_hex_color(color) {
        u32::from_str_radix(&color[1..], 16).unwrap_or(0x8b8e98)
    } else {
        0x8b8e98
    };
    let (r, g, b) = ((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff);
    let l = (r * 299 + g * 587 + b * 114) / 1000;
    let l = (l * 6 / 10 + 30).min(255);
    format!("#{l:02x}{l:02x}{l:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resident_keeps_its_colour_or_is_given_one_by_its_id() {
        assert_eq!(resident_color("jeff", Some("#AABBCC")), "#aabbcc");
        assert_eq!(
            resident_color("jeff", Some("teal")),
            resident_color("jeff", None)
        );
        assert_eq!(resident_color("jeff", None), resident_color("jeff", None));
        assert!(PALETTE.contains(&resident_color("gholam", None).as_str()));
        assert_eq!(resident_color(ORCHESTRATOR_ID, None), ORCHESTRATOR_COLOR);
    }

    #[test]
    fn the_face_follows_what_its_session_does() {
        assert_eq!(Mood::of(None, false), Mood::Stopped);
        assert_eq!(Mood::of(Some(AgentActivity::Working), false), Mood::Stopped);
        assert_eq!(Mood::of(Some(AgentActivity::Working), true), Mood::Working);
        assert_eq!(
            Mood::of(Some(AgentActivity::NeedsInput), true),
            Mood::Attention
        );
        assert_eq!(
            Mood::of(Some(AgentActivity::Blocked), true),
            Mood::Attention
        );
        assert_eq!(Mood::of(Some(AgentActivity::Waiting), true), Mood::Idle);
        assert_eq!(Mood::of(Some(AgentActivity::Stopped), true), Mood::Stopped);
        assert_eq!(Mood::of(None, true), Mood::Idle);
    }

    /// The web client draws the same face (`web/src/utils/residents.ts`);
    /// both are held to this file: a blob per mood, in `Mood` order, then
    /// every other shape idle, in `Shape::ALL` order.
    #[test]
    fn the_face_is_the_one_the_web_client_draws() {
        let fixture = include_str!("../fixtures/resident_faces.txt");
        let moods = [Mood::Idle, Mood::Working, Mood::Attention, Mood::Stopped];
        let faces: Vec<(Shape, Mood)> = moods
            .map(|mood| (Shape::Blob, mood))
            .into_iter()
            .chain(Shape::ALL[1..].iter().map(|shape| (*shape, Mood::Idle)))
            .collect();
        let lines: Vec<&str> = fixture.lines().collect();
        assert_eq!(lines.len(), faces.len());
        for ((shape, mood), line) in faces.into_iter().zip(lines) {
            assert_eq!(face_svg(shape, "#56b6c2", mood), line, "{shape:?} {mood:?}");
        }
    }

    #[test]
    fn a_shape_is_written_by_name_and_an_unknown_one_reads_as_a_blob() {
        for shape in Shape::ALL {
            let json = serde_json::to_value(shape).unwrap();
            assert_eq!(json, shape.id());
            assert_eq!(serde_json::from_value::<Shape>(json).unwrap(), shape);
        }
        assert_eq!(
            serde_json::from_value::<Shape>("dragon".into()).unwrap(),
            Shape::Blob
        );
        // From a daemon that predates shapes, and to a client that does.
        let old = serde_json::json!({ "id": "jeff", "name": "Jeff", "color": "#56b6c2" });
        let jeff: ApiResident = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(jeff.shape, Shape::Blob);
        assert_eq!(serde_json::to_value(jeff).unwrap(), old);
    }

    #[test]
    fn every_face_is_one_svg_in_its_colour() {
        for mood in [Mood::Idle, Mood::Working, Mood::Attention, Mood::Stopped] {
            let svg = face_svg(Shape::Blob, "#56b6c2", mood);
            assert!(
                svg.starts_with("<svg") && svg.ends_with("</svg>"),
                "{mood:?}"
            );
            assert_eq!(svg.contains("#56b6c2"), mood != Mood::Stopped, "{mood:?}");
        }
        // Shut eyes have no pupils.
        assert!(!face_svg(Shape::Blob, "#56b6c2", Mood::Stopped).contains("<circle"));
        // Something that is not a colour never reaches the document.
        assert!(!face_svg(Shape::Blob, "\"/><script>", Mood::Idle).contains("script"));
    }
}
