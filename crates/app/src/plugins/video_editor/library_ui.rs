//! The library: every video of the project's video folders, as cards (open the ones made for the
//! editor, watch the rest), with a context menu.

use gpui::{AnyElement, ClickEvent, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent, SharedString, Window, div, prelude::*, px};

use super::editor::{Dialog, VideoEditor};
use super::model::{self, LibraryItem};
use crate::theme;

pub(super) const GREEN: u32 = 0x30d158;
pub(super) const ORANGE: u32 = 0xff9f0a;

/// Text button used across the editor.
pub(super) fn button(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .px(px(10.))
        .h(px(26.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(theme::rgb(theme::TEXT_MUTED))
        .hover(|s| s.bg(theme::rgb(theme::HOVER)).text_color(theme::rgb(theme::TEXT)))
        .child(label.into())
}

pub(super) fn primary(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, enabled: bool) -> gpui::Stateful<gpui::Div> {
    let b = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .px(px(14.))
        .h(px(28.))
        .rounded(px(7.))
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::rgb(0xffffff))
        .child(label.into());
    if enabled { b.cursor_pointer().bg(theme::rgb(theme::BRAND_EDGE)).hover(|s| s.bg(theme::rgb(theme::ACCENT))) } else { b.bg(theme::rgb(theme::SELECTED)).opacity(0.5) }
}

pub(super) fn dot(color: u32) -> gpui::Div {
    div().size(px(6.)).rounded_full().flex_none().bg(theme::rgb(color))
}

fn ago(ms: f64) -> String {
    let secs = ((super::jobs::now_ms() - ms) / 1000.).max(0.);
    match secs {
        s if s < 60. => "ahora".into(),
        s if s < 3600. => format!("hace {} min", (s / 60.) as u64),
        s if s < 86400. => format!("hace {} h", (s / 3600.) as u64),
        s if s < 86400. * 30. => format!("hace {} d", (s / 86400.) as u64),
        s => format!("hace {} meses", (s / 86400. / 30.) as u64),
    }
}

impl VideoEditor {
    pub(super) fn render_library(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = div().id("video-library").flex_1().min_h_0().overflow_y_scroll().px(px(28.)).pb(px(40.)).flex().flex_col();
        if self.roots.is_empty() {
            body = body.child(
                div().flex_1().flex().items_center().justify_center().child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .max_w(px(420.))
                        .child(gpui::svg().path("icons/video-camera.svg").size(px(34.)).text_color(theme::rgb(theme::TEXT_FAINT)))
                        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Este proyecto no tiene videos"))
                        .child(div().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT_MUTED)).text_center().child("Una carpeta de videos es la que tiene un video-studio.json ({\"name\": \"…\"}). Ábrela como repositorio del proyecto y aparecerá aquí.")),
                ),
            );
        } else if let Some(lib) = self.library.clone() {
            for (root_ix, (root, items)) in lib.into_iter().enumerate() {
                let studio: Vec<LibraryItem> = items.iter().filter(|i| i.studio).cloned().collect();
                let plain: Vec<LibraryItem> = items.iter().filter(|i| !i.studio).cloned().collect();
                if studio.is_empty() && plain.is_empty() {
                    body = body.child(self.section(&root.name, Some("No tiene videos todavía"), Vec::new()));
                    continue;
                }
                if !studio.is_empty() {
                    let cards = studio.iter().map(|i| self.card(root_ix, &root.path, i, cx)).collect();
                    body = body.child(self.section(&root.name, Some("Ábrelos para editar con Claude y renderizar"), cards));
                }
                if !plain.is_empty() {
                    let cards = plain.iter().map(|i| self.card(root_ix, &root.path, i, cx)).collect();
                    body = body.child(self.section(&format!("{} · para ver", root.name), Some("Solo se ven"), cards));
                }
            }
        } else {
            body = body.child(div().mt(px(40.)).text_size(px(13.)).text_color(theme::rgb(theme::TEXT_MUTED)).child("Buscando videos…"));
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(px(52.))
                    .pl(px(84.))
                    .pr(px(20.))
                    .border_b_1()
                    .border_color(theme::rgb(theme::BORDER))
                    .bg(theme::rgb(theme::SIDEBAR_BG))
                    .child(button("ve-exit", "‹ IDE").on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(super::editor::EditorEvent::Exit))))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Videos"))
                    .child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(self.project_name.clone()))
                    .child(div().flex_1())
                    .child(button("ve-reload", "Actualizar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.reload_library(cx);
                        cx.notify();
                    }))),
            )
            .child(body)
            .into_any_element()
    }

    fn section(&self, title: &str, note: Option<&str>, cards: Vec<AnyElement>) -> gpui::Div {
        div()
            .mt(px(32.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(12.))
                    .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
                    .children(note.map(|n| div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(n.to_string()))),
            )
            .child(div().flex().flex_wrap().gap(px(22.)).children(cards))
    }

    fn card(&self, root_ix: usize, root_path: &std::path::Path, v: &LibraryItem, cx: &mut Context<Self>) -> AnyElement {
        let (status_color, status) = if !v.studio {
            (theme::TEXT_FAINT, "Solo para ver".to_string())
        } else if v.final_file.is_some() && !v.final_stale {
            (GREEN, "Final al día".to_string())
        } else if v.stale > 0 {
            (ORANGE, format!("{} de {} {} por renderizar", v.stale, v.parts, if v.parts == 1 { "parte" } else { "partes" }))
        } else {
            (ORANGE, "Falta unir las partes".to_string())
        };
        let thumb = v.thumb.as_ref().and_then(|t| self.thumbs.get(&(root_path.to_path_buf(), t.clone()))).cloned();
        let vertical = v.size.1 > v.size.0;
        let item = v.clone();
        let (open_item, menu_item) = (v.clone(), v.clone());
        let name = v.name.clone();
        div()
            .id(SharedString::from(format!("card-{root_ix}-{name}")))
            .w(px(300.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if open_item.studio {
                    this.open_video(root_ix, &open_item.name, None, cx);
                } else if let Some(f) = &open_item.final_file {
                    crate::sys::open(this.roots[root_ix].path.join(f));
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.open_menu(e.position, root_ix, menu_item.clone(), cx);
                }),
            )
            .child(
                div()
                    .relative()
                    .w(px(300.))
                    .h(px(169.))
                    .rounded(px(12.))
                    .overflow_hidden()
                    .bg(theme::rgb(0x18181c))
                    .border_1()
                    .border_color(theme::rgb(theme::BORDER))
                    .hover(|s| s.border_color(theme::rgb(theme::TEXT_FAINT)))
                    .child(match thumb {
                        Some(p) => gpui::img(p).size_full().object_fit(if vertical { gpui::ObjectFit::Contain } else { gpui::ObjectFit::Cover }).into_any_element(),
                        None => div().size_full().flex().items_center().justify_center().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child("Sin render todavía").into_any_element(),
                    })
                    .child(badge(model::clock(item.duration, 0)).absolute().bottom(px(8.)).right(px(8.)))
                    .child(badge(model::ratio(item.size).to_string()).absolute().bottom(px(8.)).left(px(8.))),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .px(px(2.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).overflow_hidden().whitespace_nowrap().text_ellipsis().child(model::title(&v.name)))
                            .child(div().text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child(format!("{}{}", if v.studio && v.parts > 1 { format!("{} partes · ", v.parts) } else { String::new() }, ago(v.updated_at)))),
                    )
                    .child(div().flex().items_center().gap(px(5.)).mt(px(2.)).flex_none().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(dot(status_color)).child(status)),
            )
            .into_any_element()
    }

    /// Right-click menu of a card.
    pub(super) fn render_lib_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let (pos, root_ix, item) = (menu.pos, menu.root, menu.item.clone());
        let root_path = self.roots.get(root_ix)?.path.clone();
        let row = |id: &'static str, label: &'static str| {
            div().id(id).flex().items_center().h(px(26.)).px(px(10.)).rounded(px(5.)).cursor_pointer().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT)).hover(|s| s.bg(theme::rgb(theme::BRAND_DEEP))).child(label)
        };
        let mut list = div()
            .w(px(220.))
            .p(px(4.))
            .rounded(px(8.))
            .bg(theme::rgb(0x202227))
            .border_1()
            .border_color(theme::rgb(0x33363d))
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
        let (a, b, c, d, e) = (item.clone(), item.clone(), item.clone(), item.clone(), item.clone());
        let (p1, p2, p3) = (root_path.clone(), root_path.clone(), root_path.clone());
        list = list.child(
            row("lm-open", if item.studio { "Abrir en el editor" } else { "Ver" }).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.menu = None;
                if a.studio {
                    this.open_video(root_ix, &a.name, None, cx);
                } else if let Some(f) = &a.final_file {
                    crate::sys::open(p1.join(f));
                }
                cx.notify();
            })),
        );
        if let Some(f) = item.final_file.clone().filter(|_| item.studio) {
            list = list.child(row("lm-final", "Ver el video final").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.menu = None;
                crate::sys::open(p2.join(&f));
                cx.notify();
            })));
        }
        list = list
            .child(row("lm-finder", "Mostrar en Finder").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.menu = None;
                crate::sys::reveal(&p3.join(&b.name));
                cx.notify();
            })))
            .child(div().h(px(1.)).my(px(4.)).bg(theme::rgb(theme::BORDER)))
            .child(row("lm-rename", "Renombrar…").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.menu = None;
                this.ask_rename(root_ix, &c.name, cx);
            })))
            .child(row("lm-trash", "Mover a la Papelera").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.menu = None;
                this.dialog = Some(Dialog::Trash { root: root_ix, name: d.name.clone() });
                cx.notify();
            })));
        let _ = e;
        Some(gpui::deferred(gpui::anchored().position(pos).snap_to_window_with_margin(px(8.)).child(list)).with_priority(1).into_any_element())
    }
}

fn badge(text: String) -> gpui::Div {
    div().px(px(6.)).py(px(2.)).rounded(px(5.)).bg(gpui::hsla(0., 0., 0., 0.7)).text_size(px(11.)).text_color(theme::rgb(theme::TEXT)).child(text)
}

#[allow(dead_code)]
fn _unused(_: &mut Window) {}
