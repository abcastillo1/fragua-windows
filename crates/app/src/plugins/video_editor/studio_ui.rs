//! The studio of one video: top bar, parts, the stage with its transport, timeline and script, and
//! the AI side (marks, suggestions, the request, history). Also the dialogs.

use gpui::{AnyElement, ClickEvent, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, SharedString, div, prelude::*, px, relative};

use super::editor::{Dialog, EditorEvent, Tab, VideoEditor, models};
use super::jobs::{Job, Kind, Status};
use super::library_ui::{GREEN, ORANGE, button, dot, primary};
use super::model::{self, Mark, Part, Suggestion, clock};
use super::webview::stage_slot;
use crate::theme;

const PANEL: u32 = 0x131316;
const RAISE: u32 = 0x1b1b20;
const BLUE: u32 = 0x0a84ff;

const QUICK: [(&str, &str); 4] = [
    ("Más ritmo", "Más ritmo: quita pausas muertas y haz que cada idea entre justo con la voz."),
    ("Más impacto", "Más impacto visual: cámara, golpes y transiciones como en las mejores partes del video."),
    ("Texto legible", "Texto más grande y legible, con buen contraste, dentro de la zona segura."),
    ("Sincronizar", "Que lo que se ve llegue exactamente cuando la voz lo dice."),
];

const RATES: [f64; 6] = [0.5, 0.75, 1., 1.25, 1.5, 2.];

fn text(size: f32, color: u32, s: impl Into<SharedString>) -> gpui::Div {
    div().text_size(px(size)).text_color(theme::rgb(color)).child(s.into())
}

fn field(input: gpui::AnyElement) -> gpui::Div {
    div().flex().items_center().min_h(px(30.)).px(px(9.)).rounded(px(8.)).bg(theme::rgb(0x0f0f12)).border_1().border_color(theme::rgb(theme::BORDER)).child(input)
}

impl VideoEditor {
    pub(super) fn render_studio(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let header = self.header(cx);
        let nav = self.nav(cx);
        let main = self.main_area(cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(div().flex().flex_1().min_h_0().child(nav).child(main))
            .into_any_element()
    }

    // ── top bar ────────────────────────────────────────────────────────────────────────────────

    fn header(&self, cx: &mut Context<Self>) -> gpui::Div {
        let s = self.studio.as_ref().expect("studio");
        let render_job = s.job_list.iter().find(|j| j.kind == Kind::Render && j.live()).cloned();
        let meta = s.project.as_ref().map(|p| {
            let total: f64 = p.parts.iter().filter(|x| !x.dir.contains('@')).map(|x| x.duration).sum();
            format!("{}{} · {}", if p.parts.len() > 1 { format!("{} partes · ", p.parts.len()) } else { String::new() }, clock(total, 0), model::ratio(p.parts[0].size))
        });
        let fin = s.project.as_ref().and_then(|p| p.final_.clone());
        let stale = s.project.as_ref().map(|p| p.parts.iter().filter(|x| x.stale).count()).unwrap_or(0);
        let up_to_date = fin.as_ref().is_some_and(|f| f.file.is_some() && !f.stale);
        let can_render = s.project.is_some() && render_job.is_none() && !up_to_date;
        let root = s.root.path.clone();
        let final_file = fin.as_ref().and_then(|f| f.file.clone());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(52.))
            .pl(px(84.))
            .pr(px(16.))
            .border_b_1()
            .border_color(theme::rgb(theme::BORDER))
            .bg(theme::rgb(PANEL))
            .child(button("st-back", "‹ Videos").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back_to_library(cx))))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(model::title(&s.name)))
            .children(meta.map(|m| text(12., theme::TEXT_FAINT, m)))
            .child(div().flex_1())
            .child(match render_job {
                Some(j) => self.render_progress(&j, cx).into_any_element(),
                None => text(
                    12.,
                    if up_to_date { GREEN } else { theme::TEXT_MUTED },
                    if s.project.is_none() {
                        String::new()
                    } else if up_to_date {
                        "● Final al día".to_string()
                    } else if stale > 0 {
                        format!("{stale} por renderizar")
                    } else {
                        "Falta unir las partes".to_string()
                    },
                )
                .into_any_element(),
            })
            .children(final_file.map(|f| {
                button("st-final", "Ver final").text_color(theme::rgb(BLUE)).on_click(cx.listener(move |_, _: &ClickEvent, _, _| crate::sys::open(root.join(&f))))
            }))
            .child(primary("st-render", "Render final", can_render).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if can_render {
                    this.open_render_dialog(cx);
                }
            })))
    }

    fn render_progress(&self, j: &Job, cx: &mut Context<Self>) -> gpui::Div {
        let n = j.steps.len().max(1);
        let done = (j.step as f64 + j.progress.unwrap_or(0.)) / n as f64;
        let id = j.id.clone();
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .text_size(px(12.))
            .text_color(theme::rgb(theme::TEXT_MUTED))
            .child(dot(BLUE))
            .child(format!("Renderizando {} ({}/{})", j.steps.get(j.step).cloned().unwrap_or_else(|| "…".into()), j.step + 1, n))
            .child(div().w(px(110.)).h(px(4.)).rounded_full().bg(gpui::hsla(0., 0., 1., 0.1)).child(div().h_full().rounded_full().bg(theme::rgb(BLUE)).w(relative(done.clamp(0.02, 1.) as f32))))
            .child(button("st-stop", "✕").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop_job(&id, cx))))
    }

    // ── parts ──────────────────────────────────────────────────────────────────────────────────

    fn nav(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let s = self.studio.as_ref().expect("studio");
        let busy_step = s.job_list.iter().find(|j| j.kind == Kind::Render && j.live()).and_then(|j| j.steps.get(j.step).cloned());
        let mut list = div().id("st-parts").w(px(200.)).flex_none().min_h_0().overflow_y_scroll().p(px(8.)).border_r_1().border_color(theme::rgb(theme::BORDER)).flex().flex_col().gap(px(4.));
        let Some(p) = &s.project else { return list };
        for (i, part) in p.parts.iter().enumerate() {
            let marks = s.saved.marks.iter().filter(|m| m.part == part.dir).count();
            let color = if busy_step.as_deref() == Some(part.name.as_str()) { BLUE } else if part.mp4.is_none() { theme::TEXT_FAINT } else if part.stale { ORANGE } else { GREEN };
            let active = i == s.part;
            list = list.child(
                div()
                    .id(("st-part", i))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .p(px(6.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme::rgb(theme::SELECTED)))
                    .hover(|d| d.bg(theme::rgb(theme::HOVER)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.go_part(i, 0., false, cx)))
                    .child(
                        div().relative().w(px(72.)).h(px(40.)).flex_none().rounded(px(6.)).overflow_hidden().bg(theme::rgb(0x1a1a1f)).child(match s.part_thumbs.get(&part.dir) {
                            Some(t) => gpui::img(t.clone()).size_full().object_fit(gpui::ObjectFit::Cover).into_any_element(),
                            None => div().size_full().into_any_element(),
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).overflow_hidden().whitespace_nowrap().text_ellipsis().child(part.name.clone()))
                            .child(div().flex().items_center().gap(px(5.)).text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(dot(color)).child(clock(part.duration, 0))),
                    )
                    .when(marks > 0, |d| d.child(div().px(px(6.)).rounded_full().bg(theme::rgb(ORANGE)).text_size(px(10.)).font_weight(FontWeight::BOLD).text_color(theme::rgb(0x000000)).child(marks.to_string()))),
            );
        }
        list
    }

    // ── stage, transport, timeline, script ─────────────────────────────────────────────────────

    fn main_area(&self, cx: &mut Context<Self>) -> gpui::Div {
        let s = self.studio.as_ref().expect("studio");
        let part = self.current_part().cloned();
        let focus_main = |this: &mut Self, _: &MouseDownEvent, w: &mut gpui::Window, _: &mut Context<Self>| w.focus(&this.focus);
        let stage = match &part {
            Some(p) => div()
                .id("st-stage")
                .relative()
                .flex_1()
                .min_h_0()
                .bg(theme::rgb(0x000000))
                .on_mouse_down(MouseButton::Left, cx.listener(focus_main))
                .child(stage_slot(s.stage.clone(), p.size))
                .into_any_element(),
            None => div().flex_1().bg(theme::rgb(0x000000)).flex().items_center().justify_center().child(text(13., theme::TEXT_MUTED, if s.error.is_some() { "" } else { "Cargando el proyecto…" })).into_any_element(),
        };
        let status = s.error.clone().map(|e| div().mx(px(16.)).mt(px(8.)).px(px(12.)).py(px(8.)).rounded(px(10.)).bg(gpui::hsla(0.0, 0.8, 0.6, 0.15)).text_size(px(12.5)).text_color(theme::rgb(theme::DELETED)).child(e));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(stage)
            .children(status)
            .child(self.transport(cx))
            .child(div().px(px(16.)).pb(px(12.)).child(self.timeline(cx)))
            .child(div().id("st-script").h(relative(0.24)).min_h(px(90.)).flex_none().overflow_y_scroll().border_t_1().border_color(theme::rgb(theme::BORDER)).on_mouse_down(MouseButton::Left, cx.listener(focus_main)).child(self.transcript(cx)))
    }

    fn transport(&self, cx: &mut Context<Self>) -> gpui::Div {
        let s = self.studio.as_ref().expect("studio");
        let dur = self.current_part().map(|p| p.duration).unwrap_or(0.);
        let chip = |on: bool, color: u32| if on { (gpui::hsla(0., 0., 1., 0.0), color) } else { (gpui::hsla(0., 0., 0., 0.), theme::TEXT_MUTED) };
        let (_, loop_c) = chip(s.loop_on, BLUE);
        let (_, safe_c) = chip(s.safe, GREEN);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .px(px(16.))
            .py(px(10.))
            .child(
                div()
                    .id("st-play")
                    .size(px(34.))
                    .flex_none()
                    .rounded_full()
                    .bg(theme::rgb(0xffffff))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|d| d.opacity(0.9))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_play();
                        cx.notify();
                    }))
                    .child(div().text_size(px(13.)).text_color(theme::rgb(0x000000)).child(if s.playing { "❚❚" } else { "▶" })),
            )
            .child(div().ml(px(8.)).w(px(150.)).text_size(px(13.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(div().flex().gap(px(4.)).child(text(13., theme::TEXT, clock(s.t, 2))).child(format!("/ {}", clock(dur, 0)))))
            .child(button("st-mark", "+ Marcar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.mark_here(cx))))
            .children(s.in_point.map(|a| text(11.5, theme::TEXT_FAINT, format!("Inicio en {}: ve al final y pulsa O", clock(a, 1)))))
            .children(s.loading.then(|| text(11.5, theme::TEXT_FAINT, "Cargando…")))
            .children(s.message.clone().filter(|_| !s.loading).map(|m| text(11.5, ORANGE, m)))
            .child(div().flex_1())
            .child(button("st-rate", format!("{}×", s.rate)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                let cur = this.studio.as_ref().map(|s| s.rate).unwrap_or(1.);
                let i = RATES.iter().position(|r| *r == cur).unwrap_or(2);
                this.set_rate(RATES[(i + 1) % RATES.len()], cx);
            })))
            .child(button("st-loop", "Repetir").text_color(theme::rgb(loop_c)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_loop(cx))))
            .child(button("st-safe", "Zona segura").text_color(theme::rgb(safe_c)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_safe(cx))))
            .child(button("st-help", "?").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.dialog = Some(Dialog::Shortcuts);
                cx.notify();
            })))
    }

    fn timeline(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.studio.as_ref().expect("studio");
        let Some(part) = self.current_part().cloned() else { return div().h(px(104.)).into_any_element() };
        let d = part.duration.max(0.1);
        let frac = move |x: f64| relative((x / d).clamp(0., 1.) as f32);
        let cell = s.timeline.clone();
        let at = {
            let cell = s.timeline.clone();
            move |x: gpui::Pixels| {
                let b = cell.get();
                let w = f64::from(f32::from(b.size.width)).max(1.);
                ((f64::from(f32::from(x - b.origin.x)) / w).clamp(0., 1.)) * d
            }
        };
        let (at1, at2, at3) = (at.clone(), at.clone(), at.clone());
        let step = if d > 90. { 10. } else if d > 30. { 5. } else { 2. };
        let mut tl = div()
            .id("st-timeline")
            .relative()
            .h(px(104.))
            .rounded(px(12.))
            .bg(theme::rgb(0x141418))
            .overflow_hidden()
            .cursor_crosshair()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, w, _| {
                    w.focus(&this.focus);
                    let t = at1(e.position.x);
                    if let Some(s) = this.studio.as_mut() {
                        s.drag = Some((t, t, false));
                        s.drag_x0 = f64::from(f32::from(e.position.x));
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let t = at2(e.position.x);
                if let Some(s) = this.studio.as_mut() {
                    s.hover_t = Some(t);
                    let x0 = s.drag_x0;
                    if let Some((a, _, moved)) = s.drag {
                        let moved = moved || (f64::from(f32::from(e.position.x)) - x0).abs() > 4.;
                        s.drag = Some((a, t, moved));
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseUpEvent, _, cx| {
                    let b = at3(e.position.x);
                    let drag = this.studio.as_mut().and_then(|s| s.drag.take());
                    if let Some((a, _, moved)) = drag {
                        if moved && (b - a).abs() > 0.1 {
                            this.mark_range(a.min(b), a.max(b), cx);
                        } else {
                            this.seek(a, cx);
                        }
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if let Some(s) = this.studio.as_mut() {
                        s.drag = None;
                        s.hover_t = None;
                    }
                    cx.notify();
                }),
            )
            .child(gpui::canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().size_full());
        // ruler
        let mut x = 0.;
        while x <= d {
            tl = tl.child(div().absolute().top_0().h_full().left(frac(x)).border_l_1().border_color(gpui::hsla(0., 0., 1., 0.05)).child(div().ml(px(4.)).mt(px(3.)).text_size(px(10.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(clock(x, 0))));
            x += step;
        }
        // narrator
        for l in &part.lines {
            tl = tl.child(
                div()
                    .absolute()
                    .top(px(22.))
                    .h(px(22.))
                    .left(frac(l.start))
                    .w(frac((l.end - l.start).max(0.2)))
                    .px(px(6.))
                    .rounded(px(5.))
                    .bg(theme::rgb(0x25344a))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(10.))
                    .line_height(px(22.))
                    .text_color(theme::rgb(0xa9c1e4))
                    .child(l.text.clone()),
            );
        }
        // key moments
        for (_, t) in &part.hits {
            tl = tl.child(div().absolute().top(px(50.)).h(px(8.)).w(px(1.)).left(frac(*t)).bg(gpui::hsla(0., 0., 1., 0.25)));
        }
        // review suggestions
        for (i, sg) in s.saved.suggestions.iter().filter(|x| x.part == part.dir).enumerate() {
            let c = match sg.level.as_str() {
                "alto" => theme::DELETED,
                "medio" => ORANGE,
                _ => theme::TEXT_MUTED,
            };
            let from = sg.from;
            tl = tl.child(
                div()
                    .id(("st-sg", i))
                    .absolute()
                    .top(px(62.))
                    .h(px(16.))
                    .min_w(px(6.))
                    .left(frac(sg.from))
                    .w(frac(sg.to.map(|t| t - sg.from).unwrap_or(0.1)))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(theme::rgb(c))
                    .bg(gpui::hsla(0., 0., 1., 0.05))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.seek(from, cx))),
            );
        }
        // marks
        for m in s.saved.marks.iter().filter(|m| m.part == part.dir) {
            let n = s.saved.marks.iter().position(|x| x.id == m.id).unwrap_or(0) + 1;
            let sel = s.selected.as_deref() == Some(m.id.as_str());
            let id = m.id.clone();
            tl = tl.child(
                div()
                    .id(SharedString::from(format!("st-m-{}", m.id)))
                    .absolute()
                    .top(px(82.))
                    .h(px(16.))
                    .min_w(px(16.))
                    .left(frac(m.from))
                    .w(frac(m.to.map(|t| t - m.from).unwrap_or(0.)))
                    .rounded(px(4.))
                    .bg(theme::rgb(if sel { ORANGE } else { 0xcc7f08 }))
                    .when(sel, |d| d.border_1().border_color(theme::rgb(0xffffff)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::rgb(0x000000))
                    .child(n.to_string())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.select_mark(id.clone(), cx))),
            );
        }
        if let Some((a, b, true)) = s.drag {
            tl = tl.child(div().absolute().top_0().h_full().left(frac(a.min(b))).w(frac((b - a).abs())).bg(gpui::hsla(0.6, 1., 0.5, 0.25)).child(div().ml(px(4.)).text_size(px(10.)).text_color(theme::rgb(theme::TEXT)).child(format!("{} s", clock((b - a).abs(), 1)))));
        }
        if let Some(h) = s.hover_t.filter(|_| s.drag.is_none()) {
            tl = tl.child(div().absolute().top_0().h_full().w(px(1.)).left(frac(h)).bg(gpui::hsla(0., 0., 1., 0.2)));
        }
        tl.child(div().absolute().top_0().h_full().w(px(2.)).left(frac(s.t)).bg(theme::rgb(0xffffff))).into_any_element()
    }

    fn transcript(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.studio.as_ref().expect("studio");
        let Some(part) = self.current_part().cloned() else { return div().into_any_element() };
        if part.lines.is_empty() {
            return div().p(px(24.)).flex().justify_center().child(text(13., theme::TEXT_MUTED, "Esta parte no tiene narración.")).into_any_element();
        }
        let t = s.t;
        let current = part.lines.iter().find(|l| t >= l.start - 0.05 && t <= l.end + 0.2).map(|l| l.id.clone());
        let mut col = div().flex().flex_col().gap(px(2.)).px(px(12.)).py(px(8.));
        for (li, l) in part.lines.iter().enumerate() {
            let is_cur = current.as_deref() == Some(l.id.as_str());
            let start = l.start;
            let editing = s.retake.as_ref().filter(|(id, _, _)| *id == l.id).map(|(_, input, _)| input.clone());
            let body: AnyElement = match editing {
                Some(input) => div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field(input.into_any_element()))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(text(11.5, theme::TEXT_FAINT, "Enter graba de nuevo la línea · Esc cancela"))
                            .child(div().flex_1()),
                    )
                    .into_any_element(),
                None => {
                    let mut words = div().flex_1().flex().flex_wrap().text_size(px(13.)).line_height(px(21.));
                    if l.words.is_empty() {
                        words = words.text_color(theme::rgb(0xc9c9cf)).child(l.text.clone());
                    }
                    for (wi, w) in l.words.iter().enumerate() {
                        let on = t >= w.start && t <= w.end + 0.12;
                        let ws = w.start;
                        words = words.child(
                            div()
                                .id(("st-w", li * 1000 + wi))
                                .px(px(1.))
                                .mr(px(4.))
                                .rounded(px(3.))
                                .cursor_pointer()
                                .when(on, |d| d.bg(theme::rgb(BLUE)).text_color(theme::rgb(0xffffff)))
                                .when(!on, |d| d.text_color(theme::rgb(if t > w.end && is_cur { theme::TEXT } else { 0xa4a4ad })).hover(|d| d.text_color(theme::rgb(theme::TEXT))))
                                .child(w.word.clone())
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.seek(ws, cx))),
                        );
                    }
                    words.into_any_element()
                }
            };
            let (lid, ltext) = (l.id.clone(), l.text.clone());
            col = col.child(
                div()
                    .id(("st-line", li))
                    .group("st-line")
                    .flex()
                    .gap(px(12.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .when(is_cur, |d| d.bg(gpui::hsla(0., 0., 1., 0.05)))
                    .child(div().id(("st-lt", li)).w(px(52.)).flex_none().pt(px(1.)).text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).cursor_pointer().child(clock(l.start, 1)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.seek(start, cx))))
                    .child(body)
                    .when(l.editable && s.retake.as_ref().is_none_or(|(id, _, _)| *id != l.id), |d| {
                        d.child(
                            div()
                                .id(("st-edit", li))
                                .flex_none()
                                .h(px(24.))
                                .px(px(6.))
                                .rounded(px(6.))
                                .invisible()
                                .group_hover("st-line", |s| s.visible())
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(theme::rgb(theme::TEXT_MUTED))
                                .hover(|d| d.bg(theme::rgb(theme::SELECTED)))
                                .child("✎")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.start_retake(&lid, &ltext, cx))),
                        )
                    }),
            );
        }
        col.into_any_element()
    }

    // ── the AI side ────────────────────────────────────────────────────────────────────────────

    pub(crate) fn ai_panel(&self, cx: &mut Context<Self>) -> gpui::Div {
        let s = self.studio.as_ref().expect("studio");
        let working = s.job_list.iter().filter(|j| j.live()).count();
        let tabs = div().flex().gap(px(4.)).p(px(8.)).border_b_1().border_color(theme::rgb(theme::BORDER)).children([(Tab::Edit, "Editar"), (Tab::History, "Historial")].into_iter().map(|(tab, label)| {
            let on = s.tab == tab;
            let label = match tab {
                Tab::Edit if !s.saved.marks.is_empty() => format!("Editar · {}", s.saved.marks.len()),
                Tab::History if working > 0 => format!("Historial ● {working}"),
                _ => label.to_string(),
            };
            div()
                .id(SharedString::from(format!("st-tab-{label}")))
                .flex_1()
                .h(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .text_size(px(12.5))
                .when(on, |d| d.bg(theme::rgb(theme::SELECTED)).text_color(theme::rgb(theme::TEXT)))
                .when(!on, |d| d.text_color(theme::rgb(theme::TEXT_MUTED)).hover(|d| d.text_color(theme::rgb(theme::TEXT))))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(s) = this.studio.as_mut() {
                        s.tab = tab;
                    }
                    cx.notify();
                }))
        }));
        let body = if s.tab == Tab::Edit { self.edit_tab(cx) } else { self.history_tab(cx) };
        div().size_full().min_h_0().flex().flex_col().bg(theme::rgb(PANEL)).child(tabs).child(body)
    }

    fn edit_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.studio.as_ref().expect("studio");
        let part = self.current_part().cloned();
        let mut list = div().id("st-edit-list").flex_1().min_h_0().overflow_y_scroll().p(px(12.)).flex().flex_col().gap(px(8.));
        let sugs: Vec<Suggestion> = s.saved.suggestions.clone();
        if !sugs.is_empty() {
            let all = sugs.clone();
            let mut sec = div().flex().flex_col().gap(px(8.)).p(px(10.)).rounded(px(12.)).border_1().border_color(theme::rgb(theme::BORDER)).child(
                div().flex().items_center().justify_between().child(text(12., theme::TEXT, format!("Sugerencias · {}", sugs.len())).font_weight(FontWeight::SEMIBOLD)).child(
                    div().id("st-sg-all").cursor_pointer().text_size(px(12.)).text_color(theme::rgb(BLUE)).child("Agregar todas").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.accept_suggestions(all.clone(), cx))),
                ),
            );
            for (i, sg) in sugs.iter().enumerate() {
                let c = match sg.level.as_str() {
                    "alto" => theme::DELETED,
                    "medio" => ORANGE,
                    _ => theme::TEXT_MUTED,
                };
                let (a, b) = (sg.clone(), sg.clone());
                let name = self.part_by_dir(&sg.part).map(|p| p.name.clone()).unwrap_or_else(|| sg.part.clone());
                sec = sec.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(gpui::hsla(0., 0., 1., 0.03))
                        .child(dot(c).mt(px(6.)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(text(11., theme::TEXT_FAINT, format!("{name} · {}{}", clock(sg.from, 1), sg.to.map(|t| format!(" – {}", clock(t, 1))).unwrap_or_default())))
                                .child(text(12.5, 0xd4d4da, sg.note.clone()))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(12.))
                                        .text_size(px(12.))
                                        .child(div().id(("st-sg-add", i)).cursor_pointer().text_color(theme::rgb(BLUE)).child("Agregar").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.accept_suggestions(vec![a.clone()], cx))))
                                        .child(div().id(("st-sg-no", i)).cursor_pointer().text_color(theme::rgb(theme::TEXT_FAINT)).hover(|d| d.text_color(theme::rgb(theme::TEXT))).child("Descartar").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dismiss_suggestion(&b, cx)))),
                                ),
                        ),
                );
            }
            list = list.child(sec);
        }
        if s.saved.marks.is_empty() {
            if sugs.is_empty() {
                list = list.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(10.))
                        .p(px(24.))
                        .child(div().size(px(44.)).rounded_full().bg(gpui::hsla(0., 0., 1., 0.05)).flex().items_center().justify_center().text_size(px(18.)).text_color(theme::rgb(theme::TEXT_MUTED)).child("◎"))
                        .child(text(13., theme::TEXT_MUTED, "Pausa y haz clic en el video, o arrastra en la línea de tiempo.").text_center()),
                );
            }
        } else {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(4.))
                    .child(text(12., theme::TEXT_MUTED, "Marcas"))
                    .child(div().id("st-clear").cursor_pointer().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).hover(|d| d.text_color(theme::rgb(theme::TEXT))).child("Quitar todas").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.clear_marks(cx)))),
            );
            for (i, m) in s.saved.marks.iter().enumerate() {
                list = list.child(self.mark_card(i, m, cx));
            }
        }
        let marks_n = s.saved.marks.len();
        let part_name = part.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        let send_label = if marks_n > 0 { format!("Enviar {}", if marks_n == 1 { "la marca".to_string() } else { format!("{marks_n} marcas") }) } else { format!("Enviar sobre {part_name}") };
        let chips = div().flex().flex_wrap().gap(px(6.)).children(QUICK.iter().enumerate().map(|(i, (label, txt))| {
            let txt = *txt;
            div()
                .id(("st-quick", i))
                .h(px(24.))
                .px(px(9.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .bg(theme::rgb(RAISE))
                .border_1()
                .border_color(theme::rgb(theme::BORDER))
                .cursor_pointer()
                .text_size(px(11.5))
                .text_color(theme::rgb(theme::TEXT_MUTED))
                .hover(|d| d.bg(theme::rgb(theme::HOVER)).text_color(theme::rgb(theme::TEXT)))
                .child(*label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(s) = this.studio.as_mut() {
                        let cur = s.note.read(cx).content.trim().to_string();
                        let next = if cur.is_empty() { txt.to_string() } else { format!("{cur}\n{txt}") };
                        s.note.update(cx, |n, cx| n.set_text(&next, cx));
                    }
                }))
        }));
        let models_seg = div().flex().p(px(2.)).gap(px(2.)).rounded(px(7.)).bg(theme::rgb(theme::APP_BG)).border_1().border_color(theme::rgb(theme::BORDER)).children(models().iter().map(|(id, label)| {
            let on = s.model == *id;
            let id = id.to_string();
            div()
                .id(SharedString::from(format!("st-model-{id}")))
                .px(px(8.))
                .h(px(20.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .cursor_pointer()
                .text_size(px(11.5))
                .when(on, |d| d.bg(theme::rgb(theme::SELECTED)).text_color(theme::rgb(theme::TEXT)).font_weight(gpui::FontWeight::MEDIUM))
                .when(!on, |d| d.text_color(theme::rgb(theme::TEXT_FAINT)).hover(|d| d.text_color(theme::rgb(theme::TEXT_MUTED))))
                .child(*label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(s) = this.studio.as_mut() {
                        s.model = id.clone();
                    }
                    cx.notify();
                }))
        }));
        let review = div()
            .id("st-review")
            .h(px(26.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(7.))
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(theme::rgb(theme::TEXT_MUTED))
            .hover(|d| d.bg(theme::rgb(theme::HOVER)).text_color(theme::rgb(theme::TEXT)))
            .child(format!("Revisar {part_name}"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.review(cx)));
        let send = div()
            .id("st-send")
            .h(px(26.))
            .pl(px(12.))
            .pr(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(7.))
            .cursor_pointer()
            .bg(theme::rgb(theme::BRAND_EDGE))
            .hover(|d| d.bg(theme::rgb(theme::ACCENT)))
            .text_size(px(12.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme::rgb(0xffffff))
            .child(send_label)
            .child(div().px(px(5.)).h(px(16.)).flex().items_center().rounded(px(4.)).bg(gpui::rgba(0xffffff26)).text_size(px(10.5)).font_weight(gpui::FontWeight::MEDIUM).child("⌘↵"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send(cx)));
        let card = div()
            .flex()
            .flex_col()
            .rounded(px(10.))
            .bg(theme::rgb(RAISE))
            .border_1()
            .border_color(theme::rgb(theme::BORDER))
            .child(div().min_h(px(64.)).px(px(12.)).pt(px(10.)).pb(px(4.)).child(s.note.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(8.))
                    .child(div().flex().items_center().gap(px(8.)).child(models_seg).child(text(11., theme::TEXT_FAINT, "Claude Code")))
                    .child(div().flex().items_center().gap(px(4.)).child(review).child(send)),
            );
        let composer = div().flex_none().flex().flex_col().gap(px(10.)).p(px(12.)).border_t_1().border_color(theme::rgb(theme::BORDER)).child(chips).child(card);
        div().flex_1().min_h_0().flex().flex_col().child(list).child(composer).into_any_element()
    }

    fn mark_card(&self, i: usize, m: &Mark, cx: &mut Context<Self>) -> AnyElement {
        let s = self.studio.as_ref().expect("studio");
        let sel = s.selected.as_deref() == Some(m.id.as_str());
        let name = self.part_by_dir(&m.part).map(|p| p.name.clone()).unwrap_or_else(|| m.part.clone());
        let (id1, id2) = (m.id.clone(), m.id.clone());
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .rounded(px(12.))
            .bg(theme::rgb(RAISE))
            .border_1()
            .border_color(theme::rgb(if sel { ORANGE } else { theme::BORDER }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().size(px(20.)).rounded_full().bg(theme::rgb(ORANGE)).flex().items_center().justify_center().text_size(px(11.)).font_weight(FontWeight::BOLD).text_color(theme::rgb(0x000000)).child((i + 1).to_string()))
                    .child(
                        div()
                            .id(("st-mc", i))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(format!("{name} · {}{}", clock(m.from, 1), m.to.map(|t| format!(" – {}", clock(t, 1))).unwrap_or_default()))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.select_mark(id1.clone(), cx))),
                    )
                    .children(m.review.then(|| div().px(px(6.)).rounded(px(4.)).bg(gpui::hsla(0., 0., 1., 0.06)).text_size(px(10.)).text_color(theme::rgb(theme::TEXT_MUTED)).child("revisión")))
                    .child(div().id(("st-mx", i)).px(px(5.)).rounded(px(5.)).cursor_pointer().text_color(theme::rgb(theme::TEXT_FAINT)).hover(|d| d.bg(theme::rgb(theme::SELECTED)).text_color(theme::rgb(theme::TEXT))).child("✕").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_mark(&id2, cx)))),
            )
            .children(m.element.as_ref().map(|e| div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.5)).text_color(theme::rgb(0x7fb6ff)).child(format!("◎ {}", e.label))))
            .children(s.mark_inputs.get(&m.id).map(|mi| field(mi.input.clone().into_any_element())))
            .into_any_element()
    }

    fn history_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.studio.as_ref().expect("studio");
        let mut list = div().id("st-history").flex_1().min_h_0().overflow_y_scroll().p(px(12.)).flex().flex_col().gap(px(8.));
        if s.job_list.is_empty() {
            list = list.child(div().p(px(32.)).flex().justify_center().child(text(13., theme::TEXT_FAINT, "Nada todavía.")));
        }
        for j in &s.job_list {
            list = list.child(self.job_card(j, cx));
        }
        list.into_any_element()
    }

    fn job_card(&self, j: &Job, cx: &mut Context<Self>) -> AnyElement {
        let (color, state) = match j.status {
            Status::Queued => (theme::TEXT_MUTED, "En cola"),
            Status::Running => (BLUE, "Trabajando"),
            Status::Done => (GREEN, "Listo"),
            Status::Failed => (theme::DELETED, "Falló"),
            Status::Stopped => (theme::TEXT_FAINT, "Detenido"),
        };
        let title = match j.kind {
            Kind::Render => format!("Render · {}", if j.steps.is_empty() { "partes".to_string() } else { j.steps.join(", ") }),
            Kind::Claude => format!("Edición · {} {}", j.marks.len(), if j.marks.len() == 1 { "marca" } else { "marcas" }),
            Kind::Review => format!("Revisión · {}", j.part.as_deref().and_then(|p| self.part_by_dir(p)).map(|p| p.name.clone()).unwrap_or_default()),
            Kind::Voice => format!("Voz · {}", j.line.clone().unwrap_or_default()),
        };
        let detail = match (j.kind, j.status) {
            (Kind::Claude, Status::Running) if j.prompt_file.is_none() => "Guardando archivos y sacando los cuadros de las marcas…".to_string(),
            (Kind::Claude, Status::Running) if !j.sent => "Enviando a la terminal de Claude…".to_string(),
            (Kind::Claude, Status::Running) => "Claude está trabajando en su terminal. Al dejar de cambiar archivos, se comparan los cuadros.".to_string(),
            (Kind::Review, Status::Running) if j.sent => "Claude está revisando en su terminal…".to_string(),
            (Kind::Claude, Status::Done) if !j.changed.is_empty() => format!("Cambió {}", j.changed.join(", ")),
            _ => String::new(),
        };
        let id = j.id.clone();
        let mut actions = div().flex().flex_wrap().gap(px(10.)).text_size(px(12.));
        let act = |id: SharedString, label: &'static str, c: u32| div().id(id).cursor_pointer().text_color(theme::rgb(c)).hover(|d| d.opacity(0.8)).child(label);
        if j.live() {
            let i = id.clone();
            actions = actions.child(act(format!("j-stop-{id}").into(), "Detener", theme::TEXT_MUTED).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop_job(&i, cx))));
            if j.kind == Kind::Claude && j.sent {
                let i = id.clone();
                actions = actions.child(act(format!("j-fin-{id}").into(), "Claude terminó", BLUE).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.finish_job(&i, cx))));
            }
        }
        if j.kind == Kind::Claude && !j.frames.is_empty() && !j.live() {
            let i = id.clone();
            actions = actions.child(act(format!("j-cmp-{id}").into(), "Comparar", BLUE).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.dialog = Some(Dialog::Compare(i.clone()));
                cx.notify();
            })));
        }
        if matches!(j.kind, Kind::Claude | Kind::Voice) && j.status == Status::Done && j.undone.is_none() && (!j.changed.is_empty() || j.kind == Kind::Voice) {
            let i = id.clone();
            actions = actions.child(act(format!("j-undo-{id}").into(), "Deshacer", ORANGE).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.undo_job(&i, cx))));
        }
        if let (Some(out), true) = (j.output.clone(), j.status == Status::Done) {
            let root = self.studio.as_ref().map(|s| s.root.path.clone()).unwrap_or_default();
            actions = actions.child(act(format!("j-open-{id}").into(), "Ver el video", BLUE).on_click(cx.listener(move |_, _: &ClickEvent, _, _| crate::sys::open(root.join(&out)))));
        }
        if !j.live() {
            let i = id.clone();
            actions = actions.child(act(format!("j-rm-{id}").into(), "Quitar", theme::TEXT_FAINT).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dismiss_job(&i, cx))));
        }
        let log: Vec<String> = j.log.iter().rev().take(4).rev().cloned().collect();
        let progress = (j.kind == Kind::Render && j.live()).then(|| {
            let n = j.steps.len().max(1);
            ((j.step as f64 + j.progress.unwrap_or(0.)) / n as f64) as f32
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .rounded(px(12.))
            .bg(theme::rgb(RAISE))
            .border_1()
            .border_color(theme::rgb(theme::BORDER))
            .child(div().flex().items_center().gap(px(8.)).child(dot(color)).child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).child(title)).child(text(11., color, state)))
            .children(progress.map(|p| div().h(px(3.)).rounded_full().bg(gpui::hsla(0., 0., 1., 0.1)).child(div().h_full().rounded_full().bg(theme::rgb(BLUE)).w(relative(p.clamp(0.02, 1.))))))
            .children((!detail.is_empty()).then(|| text(11.5, theme::TEXT_MUTED, detail)))
            .children((!j.note.trim().is_empty()).then(|| text(11.5, theme::TEXT_FAINT, format!("“{}”", j.note.trim()))))
            .children(log.into_iter().map(|l| div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(l)))
            .children(j.suggestions.first().map(|_| text(11.5, theme::TEXT_MUTED, format!("{} sugerencias agregadas a Editar", j.suggestions.len()))))
            .child(actions)
            .into_any_element()
    }

    // ── dialogs ────────────────────────────────────────────────────────────────────────────────

    pub(super) fn render_dialog(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.dialog.as_ref()?;
        let card = |w: f32| div().w(px(w)).max_h(relative(0.86)).flex().flex_col().p(px(20.)).rounded(px(16.)).bg(theme::rgb(PANEL)).border_1().border_color(theme::rgb(theme::BORDER)).shadow_lg().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let content: AnyElement = match d {
            Dialog::Trash { root, name } => {
                let (root, name) = (*root, name.clone());
                let n = name.clone();
                card(380.)
                    .gap(px(10.))
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(format!("¿Eliminar {}?", model::title(&name))))
                    .child(text(13., theme::TEXT_MUTED, "La carpeta va a la Papelera: puedes recuperarla desde ahí."))
                    .child(
                        div()
                            .mt(px(10.))
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(button("dl-cancel", "Cancelar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.dialog = None;
                                cx.notify();
                            })))
                            .child(primary("dl-trash", "Eliminar", true).bg(theme::rgb(theme::DELETED)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.trash_video(root, &n, cx)))),
                    )
                    .into_any_element()
            }
            Dialog::Rename { input, .. } => card(380.)
                .gap(px(10.))
                .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Renombrar la carpeta"))
                .child(field(input.clone().into_any_element()))
                .child(text(11.5, theme::TEXT_FAINT, "Enter guarda · Esc cancela"))
                .into_any_element(),
            Dialog::Shortcuts => {
                let rows = [
                    ("Espacio", "Play / pausa"),
                    ("Clic en el video", "Pausado: señalar ese elemento"),
                    ("Arrastrar en la línea", "Marcar un tramo"),
                    ("M", "Marcar este segundo"),
                    ("I … O", "Marcar de I a O"),
                    ("← →", "1 s (con Shift, 5 s)"),
                    (", .", "Un cuadro"),
                    ("[ ]", "Parte anterior / siguiente"),
                    ("L", "Repetir la marca elegida"),
                    ("Z", "Zona segura"),
                    ("Supr", "Borrar la marca elegida"),
                    ("⌘ Enter", "Enviar a Claude"),
                ];
                card(360.)
                    .gap(px(8.))
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).mb(px(4.)).child("Atajos"))
                    .children(rows.into_iter().map(|(k, v)| div().flex().justify_between().gap(px(12.)).text_size(px(12.5)).child(div().px(px(6.)).rounded(px(4.)).border_1().border_color(theme::rgb(theme::BORDER)).bg(gpui::hsla(0., 0., 1., 0.05)).child(k)).child(text(12.5, theme::TEXT_MUTED, v))))
                    .into_any_element()
            }
            Dialog::Render { selected, join } => {
                let (selected, join) = (selected.clone(), *join);
                let s = self.studio.as_ref();
                let parts: Vec<Part> = s.and_then(|s| s.project.as_ref()).map(|p| p.parts.clone()).unwrap_or_default();
                let has_join = s.and_then(|s| s.project.as_ref()).and_then(|p| p.final_.as_ref()).is_some_and(|f| f.join);
                let chosen: Vec<String> = parts.iter().filter(|p| selected.contains(&p.dir)).map(|p| p.dir.clone()).collect();
                let go = chosen.clone();
                let mut c = card(420.).gap(px(10.)).child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Render"));
                c = c.child(text(12.5, theme::TEXT_MUTED, "Elige qué partes renderizar. Las que cambiaron están marcadas."));
                let mut rows = div().id("dl-parts").max_h(px(300.)).overflow_y_scroll().flex().flex_col().gap(px(2.));
                for (i, p) in parts.iter().enumerate() {
                    let on = selected.contains(&p.dir);
                    let dir = p.dir.clone();
                    rows = rows.child(
                        div()
                            .id(("dl-part", i))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|d| d.bg(theme::rgb(theme::HOVER)))
                            .child(check(on))
                            .child(div().flex_1().text_size(px(13.)).child(p.name.clone()))
                            .child(text(11.5, if p.mp4.is_none() { theme::TEXT_FAINT } else if p.stale { ORANGE } else { GREEN }, if p.mp4.is_none() { "sin render" } else if p.stale { "cambió" } else { "al día" }))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(Dialog::Render { selected, .. }) = this.dialog.as_mut() {
                                    if !selected.remove(&dir) {
                                        selected.insert(dir.clone());
                                    }
                                }
                                cx.notify();
                            })),
                    );
                }
                c = c.child(rows);
                if has_join {
                    c = c.child(
                        div()
                            .id("dl-join")
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(8.))
                            .cursor_pointer()
                            .child(check(join))
                            .child(text(13., theme::TEXT, "Unir las partes en el video final"))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                if let Some(Dialog::Render { join, .. }) = this.dialog.as_mut() {
                                    *join = !*join;
                                }
                                cx.notify();
                            })),
                    );
                }
                c.child(
                    div()
                        .mt(px(10.))
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(button("dl-cancel", "Cancelar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.dialog = None;
                            cx.notify();
                        })))
                        .child(primary("dl-go", "Renderizar", !chosen.is_empty() || join).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let join = matches!(this.dialog, Some(Dialog::Render { join: true, .. }));
                            this.render(go.clone(), join, cx);
                        }))),
                )
                .into_any_element()
            }
            Dialog::Compare(id) => {
                let job = self.studio.as_ref().and_then(|s| s.job_list.iter().find(|j| &j.id == id)).cloned();
                let root = self.studio.as_ref().map(|s| s.root.path.clone()).unwrap_or_default();
                let mut c = card(860.).gap(px(12.)).child(div().flex().items_center().child(div().flex_1().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Antes y después")).child(button("dl-close", "Cerrar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.dialog = None;
                    cx.notify();
                }))));
                let mut grid = div().id("dl-frames").overflow_y_scroll().flex().flex_col().gap(px(14.));
                if let Some(job) = job {
                    for (i, f) in job.frames.iter().enumerate() {
                        let name = self.part_by_dir(&f.part).map(|p| p.name.clone()).unwrap_or_else(|| f.part.clone());
                        let size = self.part_by_dir(&f.part).map(|p| p.size).unwrap_or((16, 9));
                        let h = if size.1 > size.0 { 300. } else { 190. };
                        let w = h * size.0 as f32 / size.1.max(1) as f32;
                        let img = |rel: Option<String>| match rel.map(|r| root.join(r.split('?').next().unwrap_or(&r))) {
                            Some(p) if p.exists() => gpui::img(p).w(px(w)).h(px(h)).object_fit(gpui::ObjectFit::Contain).into_any_element(),
                            _ => div().w(px(w)).h(px(h)).flex().items_center().justify_center().rounded(px(8.)).bg(gpui::hsla(0., 0., 1., 0.04)).text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child("sin cuadro").into_any_element(),
                        };
                        grid = grid.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(text(12., theme::TEXT_MUTED, format!("Marca {} · {name} · {}", f.mark + 1, clock(f.t, 2))))
                                .child(div().flex().gap(px(12.)).child(div().flex().flex_col().gap(px(4.)).child(text(11., theme::TEXT_FAINT, "Antes")).child(img(Some(f.before.clone())))).child(div().flex().flex_col().gap(px(4.)).child(text(11., theme::TEXT_FAINT, "Después")).child(img(f.after.clone()))))
                                .id(("dl-frame", i)),
                        );
                    }
                }
                c = c.child(grid);
                c.into_any_element()
            }
        };
        Some(
            div()
                .id("ve-dialog")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::hsla(0., 0., 0., 0.6))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.dialog = None;
                        cx.notify();
                    }),
                )
                .child(content)
                .into_any_element(),
        )
    }
}

fn check(on: bool) -> gpui::Div {
    div()
        .size(px(16.))
        .flex_none()
        .rounded(px(4.))
        .border_1()
        .border_color(theme::rgb(if on { BLUE } else { theme::TEXT_FAINT }))
        .when(on, |d| d.bg(theme::rgb(BLUE)))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .text_color(theme::rgb(0xffffff))
        .child(if on { "✓" } else { "" })
}

impl gpui::Render for VideoEditor {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.studio.is_some() { self.render_studio(cx) } else { self.render_library(cx) };
        let menu = self.render_lib_menu(cx);
        let dialog = self.render_dialog(cx);
        let toast = self.toast.clone().map(|t| {
            div().absolute().top(px(14.)).left_0().right_0().flex().justify_center().child(div().px(px(14.)).py(px(7.)).rounded_full().bg(theme::rgb(0x000000)).border_1().border_color(theme::rgb(theme::BORDER)).text_size(px(13.)).shadow_lg().child(t))
        });
        div()
            .id("video-editor")
            .key_context("VideoEditor")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(theme::rgb(theme::APP_BG))
            .text_color(theme::rgb(theme::TEXT))
            .font_family(theme::UI_FONT)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| this.on_key(e, window, cx)))
            .child(body)
            .children(menu)
            .children(dialog)
            .children(toast)
    }
}

#[allow(dead_code)]
fn _events(_: EditorEvent) {}
