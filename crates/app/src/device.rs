//! A device drawn as itself. Its screen fills as a transfer gets on, so the target, the
//! progress and the result are one object.

use para_send_core::{Form, bytes};
use parallax::{gpui::relative, icons::icon, prelude::*};

use crate::hub::{Errand, Job, JobState};

/// The proportions of a drawing, in pixels. To draw another form: a row in [`drawing_of`].
struct Drawing {
    screen: (f32, f32),
    /// Below the screen, top to bottom: width and height.
    below: &'static [(f32, f32)],
}

const LAPTOP: Drawing = Drawing { screen: (72., 47.), below: &[(92., 5.)] };
const DESKTOP: Drawing = Drawing { screen: (80., 47.), below: &[(12., 6.), (32., 3.)] };
/// Between the edge of the screen and what fills it.
const BEZEL: f32 = 3.;

fn drawing_of(form: Form) -> &'static Drawing {
    match form {
        Form::Laptop => &LAPTOP,
        Form::Desktop => &DESKTOP,
    }
}

/// How full the screen is, and the sign on it.
fn on_screen(job: Option<&Job>) -> (f32, Option<&'static str>) {
    let Some(job) = job else { return (0., None) };
    match &job.state {
        JobState::Waiting | JobState::Stopping | JobState::Stopped => (0., Some("ellipsis")),
        JobState::Moving { done, size } => (if *size == 0 { 1. } else { (*done as f64 / *size as f64) as f32 }, None),
        JobState::Done { .. } => (1., Some("check")),
        JobState::Failed(_) => (0., Some("circle-alert")),
    }
}

pub fn draw(form: Form, job: Option<&Job>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (colors, radius) = (theme.colors, theme.radius);
    let Drawing { screen: (width, height), below } = drawing_of(form);
    let (full, sign) = on_screen(job);
    let sign_color = match job.map(|job| &job.state) {
        Some(JobState::Failed(_)) => colors.danger,
        _ if full == 1. => colors.primary_foreground,
        _ => colors.muted_foreground,
    };
    let last = below.len() - 1;
    div()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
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
                        .children(sign.map(|name| div().relative().child(icon(name).size(px(18.)).color(sign_color)))),
                ),
        )
        .children(below.iter().enumerate().map(move |(index, (width, height))| {
            let part = div().w(px(*width)).h(px(*height)).bg(colors.muted_foreground);
            if index == last { part.rounded_b(radius.sm) } else { part }
        }))
}

/// What the device is doing, in a line.
pub fn status(job: &Job) -> String {
    let leaving = job.errand.is_none();
    match &job.state {
        JobState::Waiting => "Waiting…".to_owned(),
        JobState::Moving { done, size } => {
            format!("{}% of {}", percent(*done, *size), bytes(*size))
        }
        JobState::Stopping | JobState::Stopped => "Stopping…".to_owned(),
        JobState::Done { left_out: 0, .. } if leaving => format!("Sent you {}", job.title),
        JobState::Done { left_out: 0, .. } => match job.errand {
            Some(Errand::Pair) => "Paired".to_owned(),
            _ => "Sent".to_owned(),
        },
        JobState::Done { left_out, .. } => format!("Sent, except {left_out} that can't be"),
        // Why is under the devices, where there is room for it.
        JobState::Failed(_) => match job.errand {
            None => "Didn't arrive".to_owned(),
            Some(Errand::Pair) => "Not paired".to_owned(),
            Some(_) => "Not sent".to_owned(),
        },
    }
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
