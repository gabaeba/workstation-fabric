//! The Clipboard page: what is on its way, then the clipboard history or the
//! files that ended (D74 to D77).

use gpui::{
    AnyElement, Context, Div, FontWeight, KeyDownEvent, ObjectFit, Role, Stateful, Window, div,
    img, prelude::*,
};
use wsf_core::clip::ClipKind;
use wsf_core::control::Snapshot;

use super::icons::Icon;
use super::kit::{Kind, Tone, Ui, eid, px};
use super::{MainWindow, Page, on_run, send_files};
use crate::model::{self, ClipPanel, ClipRow, Command, FileRow};
use crate::{i18n, tr};

impl MainWindow {
    pub(super) fn clipboard(&self, ui: &Ui, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let Some(s) = &store.snapshot else {
            return self.waiting(ui, Page::Clipboard, cx);
        };
        let live = store.live().is_some();
        let os = std::env::consts::OS;
        let kind = model::device_kind(os);
        let now = model::Now::read();
        let rows = model::file_rows(s, &now, os);
        let (mut running, ended): (Vec<FileRow>, Vec<FileRow>) =
            rows.into_iter().partition(|row| row.cancel.is_some());
        running.extend(model::clips_in_progress(s, &now));
        let clips = model::clip_rows(s, &now, os);
        let list_files = (self.list_files).unwrap_or(clips.is_empty() && !ended.is_empty());

        let (targets, none) = match model::send_targets(s) {
            Ok(targets) => (targets, None),
            Err(why) => (Vec::new(), Some(why)),
        };
        let send = targets.into_iter().map(|(peer, label)| {
            let store = self.store.clone();
            ui.action(
                eid(format!("send-file-{peer}")),
                Icon::Send,
                label,
                Kind::Primary,
            )
            .when(live, |b| {
                b.on_click(move |_, _, cx| send_files(&store, peer, cx))
            })
            .into_any_element()
        });
        let in_progress = (!running.is_empty()).then(|| {
            div()
                .mb(px(24.))
                .child(ui.section("running-label", tr!("In progress")).mt(px(4.)))
                .child(ui.group().child(self.file_list(
                    ui,
                    "list-running",
                    tr!("In progress"),
                    running,
                    live,
                )))
        });
        let choice = |id: &'static str, label: &'static str, files: bool| {
            ui.segment(id, label, files == list_files)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.list_files = Some(files);
                    this.store.update(cx, |s, _| s.close_clip());
                    cx.notify();
                }))
        };
        let clear = match list_files {
            true if ended.is_empty() => None,
            false if clips.is_empty() => None,
            true => Some((tr!("Clear finished"), Command::ClearTransfers)),
            false => Some((tr!("Clear history"), Command::ClearClips)),
        };
        let clear = clear.map(|(label, command)| {
            ui.button("clear-list", label, Kind::Quiet)
                .when(live, |b| b.on_click(on_run(&self.store, command)))
        });
        let heading = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                ui.segments("clipboard-list", tr!("What the list shows"))
                    .child(choice("list-copied", tr!("Copied"), false))
                    .child(choice("list-files", tr!("Files"), true)),
            )
            .children(clear);
        let note = |text: String| ui.muted("list-note", text).mt(px(10.)).mb(px(4.));
        let list = match list_files {
            true if ended.is_empty() => ui.card().p(px(20.)).mt(px(12.)).child(ui.text(
                "no-files",
                tr!(
                    "Files sent with \u{201c}Send a file…\u{201d}, and files another device sent \
                     to this {kind}, are listed here with what became of them.",
                    kind
                ),
            )),
            true => div()
                .child(note(
                    tr!("Finished transfers stay here after a restart.").into(),
                ))
                .child(self.file_list(ui, "list-ended", tr!("Files"), ended, live)),
            false if clips.is_empty() => ui
                .card()
                .p(px(20.))
                .mt(px(12.))
                .child(ui.text(
                    "no-clips",
                    tr!(
                        "While the clipboard is shared, what is copied on this {kind} or on the \
                         other device is listed here, and can be copied again: text, images and \
                         files.",
                        kind
                    ),
                ))
                .child(ui.muted("sharing", model::sharing_text(s, os)).mt(px(8.)))
                .child(
                    ui.alone(
                        ui.more("to-devices", tr!("Open Devices"))
                            .ml(px(-8.))
                            .mt(px(6.))
                            .on_click(cx.listener(|this, _, _, cx| this.go(Page::Devices, cx))),
                    ),
                ),
            false => div()
                .child(note(format!(
                    "{} {}",
                    tr!("Copied items stay in memory until the background service stops."),
                    model::sharing_text(s, os)
                )))
                .child(self.clip_list(ui, s, clips, cx))
                .children(model::apps_text(s).map(|text| ui.muted("apps-note", text).mt(px(10.)))),
        };
        div()
            .child(ui.header(tr!("Clipboard"), none, send))
            .children(in_progress)
            .child(heading)
            .child(list)
            .into_any_element()
    }

    /// Files and large copies, one row each: what happened, how far it is, and
    /// Cancel or "Show in folder".
    fn file_list(
        &self,
        ui: &Ui,
        id: &'static str,
        label: &'static str,
        rows: Vec<FileRow>,
        live: bool,
    ) -> Stateful<Div> {
        let count = rows.len();
        let rows = rows.into_iter().enumerate().map(|(i, row)| {
            let key = row.key;
            let icon = match (row.warn, row.progress, &row.cancel, row.incoming) {
                (true, ..) => Icon::Warning,
                // One file at a time goes to each device.
                (_, None, Some(_), _) => Icon::Clock,
                (_, _, _, true) => Icon::Receive,
                (_, _, _, false) => Icon::Send,
            };
            let running = row.progress.is_some();
            let action = match (row.cancel, row.reveal) {
                (Some(cancel), _) => Some(
                    ui.button(eid(format!("{key}-cancel")), tr!("Cancel"), Kind::Link)
                        .aria_label(i18n::labeled(tr!("Cancel"), &row.title))
                        .when(live, |b| b.on_click(on_run(&self.store, cancel))),
                ),
                (None, Some(path)) => Some(
                    ui.button(
                        eid(format!("{key}-reveal")),
                        tr!("Show in folder"),
                        Kind::Normal,
                    )
                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
                ),
                (None, None) => None,
            };
            let percent = row.progress.map(|done| {
                // The bar beside it says it to a screen reader.
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui.t.link)
                    .child(tr!("{n}%", n = (done * 100.).floor()))
            });
            let bar = row
                .progress
                .map(|done| ui.progress(format!("{key}-bar"), &row.title, done));
            let tone = if row.warn { Tone::Warn } else { Tone::Muted };
            ui.item(i == 0)
                .id(eid(key.clone()))
                .role(Role::ListItem)
                .aria_position_in_set(i + 1)
                .aria_size_of_set(count)
                .child(ui.tile(icon, running))
                .child(
                    div()
                        .flex_1()
                        .min_w(ui.least_words() + px(30.))
                        .child(
                            div()
                                .flex()
                                .gap(px(12.))
                                .child(ui.words(&key, row.title, row.detail, tone))
                                .children(percent),
                        )
                        .children(bar),
                )
                .when(!row.when.is_empty(), |d| {
                    d.child(ui.muted(eid(format!("{key}-when")), row.when).flex_none())
                })
                .children(action)
        });
        div()
            .id(id)
            .role(Role::List)
            .aria_label(label)
            .children(rows)
    }

    /// The clipboard history, one row each: what was copied, where it came from
    /// and went, "Copy here", and beside it the way to share it as well.
    fn clip_list(
        &self,
        ui: &Ui,
        s: &Snapshot,
        rows: Vec<ClipRow>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let store = self.store.read(cx);
        let (thumbnails, live) = (&store.thumbnails, store.live().is_some());
        let count = rows.len();
        let rows = rows.into_iter().enumerate().map(|(i, row)| {
            let key = format!("clip-{}", row.id);
            let copy = row.copy.map(|command| {
                let (label, name) = match command {
                    Command::CopyClip(_) => {
                        (tr!("Copy"), tr!("Copy again: {title}", title = row.title))
                    }
                    _ => (
                        tr!("Copy here"),
                        i18n::labeled(tr!("Copy here"), &row.title),
                    ),
                };
                ui.action(eid(format!("{key}-copy")), Icon::Copy, label, Kind::Normal)
                    .debug_selector(|| format!("{key}-copy"))
                    .aria_label(name)
                    .when(live, |b| b.on_click(on_run(&self.store, command)))
            });
            let id = row.id;
            let panel = store.clip_panel.as_ref().filter(|p| p.id == id);
            let open = panel.is_some();
            let arrow = (row.share && live).then(|| {
                ui.icon_button(
                    eid(format!("{key}-share-open")),
                    Icon::Down,
                    tr!("Copy and share: {title}", title = row.title),
                )
                .debug_selector(|| format!("{key}-share-open"))
                .border_color(ui.t.line)
                .aria_expanded(open)
                .when(self.clip_arrow == Some(id), |b| {
                    b.track_focus(&self.clip_focus.clone().tab_stop(!ui.modal))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.store.update(cx, |s, cx| {
                        s.close_clip();
                        let now = s.snapshot.as_ref().filter(|_| !open);
                        s.clip_panel = now.and_then(|now| ClipPanel::of(now, id));
                        cx.notify();
                    });
                    this.focus_arrow(id, window, cx);
                }))
            });
            let actions = copy.map(|copy| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(copy)
                    .children(arrow)
            });
            let panel = panel.map(|panel| self.clip_panel(ui, s, &key, panel, cx));
            let copied = store.copied.as_ref().filter(|c| c.id == id).map(|copied| {
                let text = copied.text(s, std::env::consts::OS);
                ui.text(eid(format!("{key}-copied")), text)
                    .debug_selector(|| format!("{key}-copied"))
                    .role(Role::Status)
                    .w_full()
                    .px(px(16.))
                    .py(px(10.))
                    .rounded(ui.radius())
                    .bg(ui.t.side)
                    .text_color(ui.t.ok)
            });
            let icon = match row.kind {
                ClipKind::Image => Icon::Image,
                ClipKind::Files => Icon::File,
                ClipKind::Text | ClipKind::FormattedText => Icon::Text,
            };
            let picture = match row.thumbnail {
                false => ui.tile(icon, false),
                // Its place stays free until the picture is here.
                true => {
                    let image = thumbnails.get(&row.id).cloned().flatten();
                    let image =
                        image.map(|image| img(image).size_full().object_fit(ObjectFit::Contain));
                    div()
                        .flex_none()
                        .w(px(96.))
                        .h(px(60.))
                        .rounded(ui.radius())
                        .overflow_hidden()
                        .bg(ui.t.side)
                        .children(image)
                }
            };
            let problems = row.problems.into_iter().enumerate().map(|(n, why)| {
                ui.muted(eid(format!("{key}-problem-{n}")), why)
                    .text_color(ui.t.warn)
            });
            ui.item(i == 0)
                .id(eid(key.clone()))
                .role(Role::ListItem)
                .aria_position_in_set(i + 1)
                .aria_size_of_set(count)
                .child(picture)
                .child(
                    div()
                        .flex_1()
                        .min_w(ui.least_words())
                        .child(
                            ui.text(eid(format!("{key}-title")), row.title)
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_clamp(2)
                                .text_ellipsis(),
                        )
                        .child(ui.muted(eid(format!("{key}-detail")), row.detail))
                        .children(problems),
                )
                .child(ui.muted(eid(format!("{key}-when")), row.when).flex_none())
                .children(actions)
                .children(panel)
                .children(copied)
                .when(open, |d| {
                    d.on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| {
                                s.close_clip();
                                cx.notify();
                            });
                            this.focus_arrow(id, window, cx);
                        }
                    }))
                })
        });
        div()
            .id("list-copied-rows")
            .role(Role::List)
            .aria_label(tr!("Copied"))
            .children(rows)
    }

    /// Puts the focus on the arrow of an entry, which opened what closes now.
    fn focus_arrow(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.clip_arrow = Some(id);
        window.focus(&self.clip_focus, cx);
        cx.notify();
    }

    /// Who gets a copy, under its entry. After other devices began or stopped
    /// sharing, their names have to be accepted before the button works, so that a
    /// click that was on its way does not send it to them.
    fn clip_panel(
        &self,
        ui: &Ui,
        s: &Snapshot,
        key: &str,
        panel: &ClipPanel,
        cx: &Context<Self>,
    ) -> Div {
        let id = panel.id;
        let send = ui
            .button(
                eid(format!("{key}-share")),
                tr!("Copy and share"),
                Kind::Primary,
            )
            .debug_selector(|| format!("{key}-share"));
        let send = match panel.changed {
            true => ui.off(send, tr!("Check the names first")),
            false => {
                let command = panel.share();
                send.on_click(cx.listener(move |this, _, window, cx| {
                    this.send(command.clone(), cx);
                    this.focus_arrow(id, window, cx);
                }))
            }
        };
        let seen = panel.to.clone();
        let changed = panel.changed.then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.))
                .mt(px(8.))
                .child(
                    ui.text(
                        eid(format!("{key}-share-changed")),
                        tr!("Other devices share the clipboard now. Check the names."),
                    )
                    .max_w_full()
                    .text_color(ui.t.warn),
                )
                .child(
                    ui.button(
                        eid(format!("{key}-share-accept")),
                        tr!("Use these devices"),
                        Kind::Normal,
                    )
                    .debug_selector(|| format!("{key}-share-accept"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |s, cx| {
                            // Only the names that were on the screen.
                            if let Some(panel) = &mut s.clip_panel
                                && panel.to == seen
                            {
                                panel.changed = false;
                            }
                            cx.notify();
                        })
                    })),
                )
        });
        let words = ui.words(
            &format!("{key}-share-to"),
            panel.title(),
            panel.names(s),
            Tone::Muted,
        );
        div()
            .w_full()
            .px(px(16.))
            .py(px(12.))
            .rounded(ui.radius())
            .bg(ui.t.accent_soft)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(words)
                    .child(send),
            )
            .children(changed)
    }
}
