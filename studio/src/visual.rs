use crate::feed::Status;
use gpui::{prelude::*, *};
pub const WARN: u32 = 0xff8188;
pub const BG: u32 = 0x101011;
pub const SIDE: u32 = 0x0b0b0c;
pub const PANEL: u32 = 0x19191b;
pub const EDGE: u32 = 0x2a2a2d;
pub const ACCENT: u32 = 0xf6f6f7;
pub const MINT: u32 = 0x43d8a4;
pub const SOFT: u32 = 0xb6b6be;
pub const INK: u32 = 0xf2f3f5;
pub const DIM: u32 = 0xb5b5bc;
pub const SUB: u32 = 0x97979f;
pub const ICONS: [&str; 7] = [
    "M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z",
    "M3 6l9-4 9 4-9 4z M3 11l9 4 9-4 M3 16l9 4 9-4",
    "M2 12h5l3-8 4 16 3-8h5",
    "M3 6h18v11H3z M6 10v3 M10 10v3 M14 10v3 M18 10v3 M6 17v2 M10 17v2 M14 17v2 M18 17v2",
    "M9 3h6 M10 3v6L4 19q-1 2 2 2h12q3 0 2-2L14 9V3 M8 14h8",
    "M3 12a9 9 0 1 0 3-6L3 8 M3 3v5h5 M12 7v5l3 2",
    "M3 13l3-9h12l3 9v6H3z M3 13h18 M6 16h1 M10 16h1",
];
pub const CPU: &str =
    "M5 5h14v14H5z M9 9h6v6H9z M9 2v3 M15 2v3 M9 19v3 M15 19v3 M2 9h3 M2 15h3 M19 9h3 M19 15h3";
pub const PAUSE: &str = "M7 5h3v14H7z M15 5h3v14h-3z";
pub const PLAY: &str = "M7 4l12 8-12 8z";
pub const FOLDER: &str = "M3 5h7l2 3h9v12H3z M3 11h18";
pub const ARROW: &str = "M4 12h16 M14 6l6 6-6 6";
pub fn icon(path: &str, color: u32, n: f32) -> Svg {
    svg().data(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{path}" stroke="white" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round" fill="none"/></svg>"#).as_bytes()).text_color(rgb(color)).size(px(n)).flex_none()
}
pub fn mark() -> Svg {
    svg().data(br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="42" viewBox="0 0 40 42"><path fill="white" fill-rule="evenodd" d="M1 3L28 9L38 16L34 23L32 18L25 17L12 40L16 22L3 13L21 18L11 11L25 14Z M26 12L30 13L30 15Z M6 19L14 24L12 30Z"/></svg>"#).size(px(38.)).text_color(rgb(ACCENT)).flex_none()
}
pub fn row() -> Div {
    div().flex().items_center()
}
pub fn col() -> Div {
    div().flex().flex_col()
}
pub fn panel() -> Div {
    col()
        .rounded(px(15.))
        .bg(rgb(PANEL))
        .p(px(19.))
        .gap(px(12.))
        .flex_none()
}
pub fn text(t: impl Into<SharedString>, n: f32, c: u32) -> Div {
    div()
        .text_size(px(n))
        .text_color(rgb(c))
        .line_height(px((n * 1.38).round()))
        .child(t.into())
}
pub fn title(t: impl Into<SharedString>) -> Div {
    text(t, 16., INK).font_weight(FontWeight::SEMIBOLD)
}
pub fn dot(color: u32) -> Div {
    div().size(px(7.)).rounded_full().bg(rgb(color)).flex_none()
}
pub fn pair(a: impl Into<SharedString>, b: impl Into<SharedString>) -> Div {
    row()
        .justify_between()
        .gap(px(8.))
        .child(text(a, 13., DIM))
        .child(text(b, 13., INK).font_weight(FontWeight::MEDIUM))
}
/// Results first: a big value over a short label.
pub fn stats(items: impl IntoIterator<Item = (&'static str, String)>) -> Div {
    let mut d = row().items_start().gap(px(16.));
    for (name, value) in items {
        d = d.child(
            col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(text(value, 22., INK).font_weight(FontWeight::SEMIBOLD))
                .child(text(name, 13., DIM)),
        );
    }
    d
}
pub fn pct(x: Option<f32>) -> String {
    x.map_or("N/A".into(), |x| format!("{x:.0}%"))
}
pub fn mem(mib: Option<u64>) -> String {
    mib.map_or("N/A".into(), |n| saqr::text::size(n << 20))
}
pub fn elapsed(t: u64) -> String {
    match t {
        0..60 => format!("{t}s"),
        60..3600 => format!("{}m", t / 60),
        _ => format!("{}h {:02}m", t / 3600, t % 3600 / 60),
    }
}

pub fn ago(t: u64) -> String {
    let d = crate::feed::now().saturating_sub(t);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", d / 60),
        3600..=86399 => format!("{}h ago", d / 3600),
        _ => format!("{}d ago", d / 86400),
    }
}
pub fn age(t: u64) -> String {
    let d = crate::feed::now().saturating_sub(t);
    match d {
        0..=1 => "Now".into(),
        2..=59 => format!("{d}s ago"),
        60..=3599 => format!("{}m ago", d / 60),
        _ => format!("{}h ago", d / 3600),
    }
}
fn series(s: &Status, total: u64, ram: bool) -> Vec<(f32, Option<f32>)> {
    let end = s.history.last().map_or(0, |m| m.time);
    s.history
        .iter()
        .filter_map(|m| {
            let offset = end.checked_sub(m.time)?;
            (offset <= 90).then_some((offset as f32, if ram { m.ram(total) } else { m.cpu }))
        })
        .collect()
}
fn nearest(points: &[(f32, Option<f32>)], age: u8) -> Option<(f32, f32)> {
    points
        .iter()
        .filter_map(|&(t, value)| Some((t, value?)))
        .filter(|(t, _)| (*t - age as f32).abs() <= 1.)
        .min_by(|(a, _), (b, _)| (a - age as f32).abs().total_cmp(&(b - age as f32).abs()))
}
#[cfg(test)]
#[::core::prelude::v1::test]
fn hover_does_not_invent_missing_samples() {
    let samples = [(30., Some(50.)), (15., None), (0., Some(0.))];
    assert_eq!(nearest(&samples, 15), None);
    assert_eq!(nearest(&samples, 0), Some((0., 0.)));
    assert_eq!(nearest(&samples, 31), Some((30., 50.)));
    assert_eq!(nearest(&samples, 65), None);
}
fn line(
    points: Vec<(f32, Option<f32>)>,
    target: Option<(f32, f32)>,
    bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
) -> impl IntoElement {
    canvas(
        move |_, _, _| points,
        move |b, data, window, _| {
            bounds.set(b);
            let width = f32::from(b.size.width);
            let height = f32::from(b.size.height);
            for i in 0..=4 {
                window.paint_quad(fill(
                    Bounds::new(
                        b.origin + point(px(0.), px(height * i as f32 / 4.)),
                        size(px(width), px(1.)),
                    ),
                    rgb(0x262628),
                ))
            }
            let mut stroke = PathBuilder::stroke(px(1.9));
            let mut area = PathBuilder::fill();
            let mut previous = None;
            let mut tip = None;
            let mut segments = 0;
            for &(age, sample) in &data {
                let Some(v) = sample else {
                    previous = None;
                    continue;
                };
                let x = width * (1. - age / 90.);
                let at = b.origin + point(px(x), px(height * (1. - v.clamp(0., 100.) / 100.)));
                if let Some(prior) = previous
                    && prior - age <= 17.
                {
                    stroke.line_to(at);
                    area.line_to(at);
                    segments += 1;
                } else {
                    if let Some(last) = tip {
                        let last: Point<Pixels> = last;
                        area.line_to(point(last.x, b.bottom()));
                        area.close();
                    }
                    stroke.move_to(at);
                    area.move_to(point(at.x, b.bottom()));
                    area.line_to(at);
                }
                previous = Some(age);
                tip = Some(at);
            }
            if let Some(last) = tip {
                area.line_to(point(last.x, b.bottom()));
                area.close();
                if segments > 0 {
                    if let Ok(shade) = area.build() {
                        window.paint_path(
                            shade,
                            linear_gradient(
                                180.,
                                linear_color_stop(rgba(0xffffff42), 0.),
                                linear_color_stop(rgba(0xffffff00), 1.),
                            ),
                        );
                    }
                    if let Ok(path) = stroke.build() {
                        window.paint_path(path, rgb(INK))
                    }
                }
                let marker = if let Some((age, v)) = target {
                    let at = b.origin
                        + point(
                            px(width * (1. - age / 90.)),
                            px(height * (1. - v.clamp(0., 100.) / 100.)),
                        );
                    window.paint_quad(fill(
                        Bounds::new(point(at.x, b.top()), size(px(1.), b.size.height)),
                        rgb(0x89898e),
                    ));
                    window.paint_quad(
                        fill(Bounds::centered_at(at, size(px(11.), px(11.))), rgb(BG))
                            .corner_radii(px(6.)),
                    );
                    at
                } else {
                    last
                };
                window.paint_quad(
                    fill(Bounds::centered_at(marker, size(px(7.), px(7.))), rgb(INK))
                        .corner_radii(px(4.)),
                );
            }
        },
    )
    .size_full()
}
pub fn metric(name: &'static str, path: &str, val: String, hint: String, c: u32) -> Div {
    panel()
        .flex_1()
        .min_w_0()
        .gap(px(4.))
        .p(px(16.))
        .child(
            row()
                .gap(px(7.))
                .child(icon(path, if c == WARN { WARN } else { DIM }, 15.))
                .child(text(name, 13., DIM)),
        )
        .child(text(val, 26., if c == WARN { WARN } else { INK }).font_weight(FontWeight::SEMIBOLD))
        .child(text(hint, 12., DIM).truncate())
}
pub fn chart(
    s: &Status,
    total: u64,
    ram: bool,
    tabs: Div,
    pointer: Option<u8>,
    cx: &mut Context<crate::Studio>,
) -> Div {
    let points = series(s, total, ram);
    let target = pointer.and_then(|age| nearest(&points, age));
    let bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
    let peak = points.iter().filter_map(|(_, v)| *v).reduce(f32::max);
    let value = if ram {
        s.current.ram(total)
    } else {
        s.current.cpu
    };
    panel()
        .flex_1()
        .min_w_0()
        .gap(px(10.))
        .child(
            row()
                .justify_between()
                .child(title(if ram { "Memory" } else { "CPU" }))
                .child(tabs),
        )
        .child(
            row()
                .gap(px(12.))
                .child(
                    text(pct(target.map(|(_, v)| v).or(value)), 26., INK)
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(text(
                    match target {
                        Some((age, _)) => format!("{age:.0}s ago"),
                        None if pointer.is_some() => "No reading".into(),
                        None => format!("Peak {}", pct(peak)),
                    },
                    12.,
                    DIM,
                )),
        )
        .child(
            row()
                .gap(px(12.))
                .child(col().h(px(144.)).justify_between().children(
                    ["100%", "75%", "50%", "25%", "0%"].map(|v| text(v, 11., SUB).text_right()),
                ))
                .child(
                    div()
                        .id("plot")
                        .flex_1()
                        .mr(px(4.))
                        .h(px(128.))
                        .child(line(points, target, bounds.clone()))
                        .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                            let b = bounds.get();
                            let x = f32::from(e.position.x - b.left());
                            let width = f32::from(b.size.width);
                            if width > 0. {
                                let age =
                                    Some(((1. - x / width) * 90.).clamp(0., 90.).round() as u8);
                                if age != s.pointer_age {
                                    s.pointer_age = age;
                                    cx.notify()
                                }
                            }
                        }))
                        .on_hover(cx.listener(|s, over: &bool, _, cx| {
                            if !over && s.pointer_age.take().is_some() {
                                cx.notify()
                            }
                        })),
                ),
        )
        .child(
            row()
                .ml(px(40.))
                .justify_between()
                .children(["90s", "60s", "30s", "Now"].map(|v| text(v, 11., SUB))),
        )
}
