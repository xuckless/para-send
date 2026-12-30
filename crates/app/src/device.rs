//! A device drawn as itself. Its screen fills as a transfer gets on, so the target, the
//! progress and the result are one object.

use std::{net::IpAddr, sync::Arc};

use para_send_core::{Form, Found, bytes};
use parallax::{gpui::relative, icons::icon, prelude::*};
use parallax_animated_svg::{Drawing, Stylesheet, Surroundings, animated_svg};
use rust_i18n::t;

use crate::hub::{Errand, Job, JobState};

/// The proportions of a drawing, in pixels. To draw another form: a row in [`shape_of`].
struct Shape {
    screen: (f32, f32),
    /// Below the screen, top to bottom: width and height.
    below: &'static [(f32, f32)],
}

const LAPTOP: Shape = Shape { screen: (72., 47.), below: &[(92., 5.)] };
const PHONE: Shape = Shape { screen: (31., 56.), below: &[] };
const TABLET: Shape = Shape { screen: (44., 56.), below: &[] };
const DESKTOP: Shape = Shape { screen: (80., 47.), below: &[(12., 6.), (32., 3.)] };
/// The tallest of them. All stand on one line, and so do the names under them.
const HEIGHT: f32 = 56.;
/// Between the edge of the screen and what fills it.
const BEZEL: f32 = 3.;

fn shape_of(form: Form) -> &'static Shape {
    match form {
        Form::Laptop => &LAPTOP,
        Form::Desktop => &DESKTOP,
        Form::Phone => &PHONE,
        Form::Tablet => &TABLET,
    }
}

/// Signs that draw themselves once, as something ends. Then they stand still and cost nothing.
const LANDED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
  <style>
    path { fill: none; stroke: currentColor; stroke-width: 2.4; stroke-linecap: round; stroke-linejoin: round;
           stroke-dasharray: 1; animation: draw .32s .08s cubic-bezier(.2, .7, .2, 1) both }
    @keyframes draw { from { stroke-dashoffset: 1; opacity: 0 } 5% { opacity: 1 } to { stroke-dashoffset: 0 } }
  </style>
  <path pathLength="1" d="M5 12.5 L10 17.5 L19.5 7"/>
</svg>"#;
const FAILED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
  <style>
    path { fill: none; stroke: currentColor; stroke-width: 2; stroke-linecap: round }
    .ring { stroke-dasharray: 1; animation: draw .36s cubic-bezier(.2, .7, .2, 1) both }
    .bang { animation: drop .2s .24s cubic-bezier(.2, .7, .2, 1) both }
    @keyframes draw { from { stroke-dashoffset: 1; opacity: 0 } 5% { opacity: 1 } to { stroke-dashoffset: 0 } }
    @keyframes drop { from { transform: translateY(-3px); opacity: 0 } }
  </style>
  <path class="ring" pathLength="1" d="M12 2.5 A9.5 9.5 0 1 1 11.99 2.5"/>
  <path class="bang" d="M12 7.5 V12.5 M12 16.4 V16.5"/>
</svg>"#;

enum Sign {
    Still(&'static str),
    Drawn(&'static str),
}

/// How full the screen is, and the sign on it.
fn on_screen(job: Option<&Job>) -> (f32, Option<Sign>) {
    let Some(job) = job else { return (0., None) };
    match &job.state {
        JobState::Waiting | JobState::Stopping | JobState::Stopped => (0., Some(Sign::Still("ellipsis"))),
        JobState::Moving { done, size } => (if *size == 0 { 1. } else { (*done as f64 / *size as f64) as f32 }, None),
        JobState::Done { .. } => (1., Some(Sign::Drawn(LANDED))),
        JobState::Failed(_) => (0., Some(Sign::Drawn(FAILED))),
    }
}

pub fn draw(form: Form, job: Option<&Job>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (colors, radius) = (theme.colors, theme.radius);
    let Shape { screen: (width, height), below } = shape_of(form);
    let (full, sign) = on_screen(job);
    let sign_color = match job.map(|job| &job.state) {
        Some(JobState::Failed(_)) => colors.danger,
        _ if full == 1. => colors.primary_foreground,
        _ => colors.muted_foreground,
    };
    let sign = sign.and_then(|sign| match sign {
        Sign::Still(name) => Some(icon(name).size(px(20.)).color(sign_color).into_any_element()),
        Sign::Drawn(svg) => {
            let around = Surroundings::new(cx).colour(sign_color);
            let drawing = Drawing::parse(svg, &Stylesheet::default(), &around);
            let drawing = drawing.inspect_err(|error| log::error!("a sign can't be drawn: {error}")).ok()?;
            // Named after the job, so the next one is drawn anew.
            let id = SharedString::from(format!("sign-{:?}", job?.id));
            Some(animated_svg(id, Arc::new(drawing)).size_full().into_any_element())
        }
    });
    div()
        .h(px(HEIGHT))
        .flex()
        .flex_col()
        .items_center()
        .justify_end()
        .child(
            div()
                .flex_none()
                .w(px(*width))
                .h(px(*height))
                .rounded(radius.md)
                .border_1()
                .border_color(colors.muted_foreground)
                .p(px(BEZEL))
                .child(
                    div()
                        .relative()
                        .size_full()
                        .rounded(radius.md - px(BEZEL))
                        .overflow_hidden()
                        .bg(colors.muted)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().absolute().bottom_0().left_0().w_full().h(relative(full)).bg(colors.primary))
                        .children(sign.map(|sign| div().relative().size(px(20.)).child(sign))),
                ),
        )
        .children(below.iter().enumerate().map(move |(index, (width, height))| {
            let part = div().flex_none().w(px(*width)).h(px(*height)).bg(colors.muted_foreground);
            if index + 1 == below.len() { part.rounded_b(radius.sm) } else { part }
        }))
}

/// What the device is doing, in a line.
pub fn status(job: &Job) -> String {
    let words = match &job.state {
        JobState::Waiting => t!("status.waiting"),
        JobState::Moving { done, size } => {
            t!("status.moving", percent = percent(*done, *size), size = bytes(*size))
        }
        JobState::Stopping | JobState::Stopped => t!("status.stopping"),
        JobState::Done { left_out: 0, .. } => match job.errand {
            None => t!("status.sent_you", title = job.title),
            Some(Errand::Pair) => t!("status.paired"),
            Some(_) => t!("status.sent"),
        },
        JobState::Done { left_out, .. } => t!("status.sent_except", count = left_out),
        // Why is under the devices, where there is room for it.
        JobState::Failed(_) => match job.errand {
            None => t!("status.not_arrived"),
            Some(Errand::Pair) => t!("status.not_paired"),
            Some(_) => t!("status.not_sent"),
        },
    };
    words.into_owned()
}

/// What tells one device from another of the same name: `Linux #51`, by the end of its address.
pub fn about(device: &Found) -> String {
    let os = match device.os.as_str() {
        "macos" => "Mac",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let tag = device.addresses.iter().find_map(|address| match address.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() => Some(ip.octets()[3]),
        _ => None,
    });
    tag.map_or(os.to_owned(), |tag| format!("{os} #{tag}"))
}

/// Never 100 before it is.
fn percent(done: u64, size: u64) -> u64 {
    (u128::from(done) * 100).checked_div(u128::from(size)).unwrap_or(100) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_is_honest() {
        for (done, size, expected) in [(0, 9, 0), (999, 1000, 99), (9, 9, 100), (0, 0, 100), (u64::MAX, u64::MAX, 100)]
        {
            assert_eq!(percent(done, size), expected, "{done} of {size}");
        }
    }
}
