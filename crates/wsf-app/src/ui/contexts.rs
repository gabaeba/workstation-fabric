//! The Contexts page: saved setups of this device and the devices they name.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, Div, FontWeight, KeyDownEvent, Role, SharedString, Stateful, Toggled,
    Window, div, prelude::*,
};
use wsf_core::audio::AudioSource;
use wsf_core::context::Difference;
use wsf_core::control::{ContextInfo, PeerInfo, Snapshot};
use wsf_core::desktop::Area;
use wsf_core::kvm::Side;

use super::icons::Icon;
use super::kit::{Kind, Tone, Type, Ui, eid, px};
use super::shell::{connected_word, device_icon};
use super::{ActionChooser, EditFor, MainWindow, NameEdit, Page};
use crate::model::{self, Command, NameFor};
use crate::{i18n, tr};

/// The most contexts that stand beside each other; more become a list.
const BESIDE: usize = 5;
/// The least and the most height of the drawing of the monitors, and what it
/// gets more for devices above or below them.
const HEIGHT: (f32, f32) = (150., 230.);
const TALLER: f32 = 90.;

impl MainWindow {
    /// The saved setups to choose from, and what switching to the chosen one
    /// does on this device (D61, D92).
    pub(super) fn contexts(
        &mut self,
        ui: &Ui,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let store = self.store.read(cx);
        let Some(s) = store.snapshot.clone() else {
            return self.waiting(ui, Page::Contexts, cx);
        };
        let busy = model::context_busy(&s, store.context_sent.as_ref());
        // Why nothing can be sent now.
        let off = match store.live() {
            None => Some(tr!("The background service is not connected")),
            Some(s) if s.context_busy => Some(tr!("Another change of a context is on its way")),
            Some(_) => None,
        };
        let os = std::env::consts::OS;
        let kind = model::device_kind(os);

        let busy = busy.map(|text| ui.banner("context-busy", text, None, false));
        if self.is_saving() {
            let detail = tr!("Save what you use now. You can switch back to it later.");
            return div()
                .child(ui.header(tr!("Contexts"), Some(detail.into()), None))
                .children(busy)
                .child(self.save_form(ui, &s, off, window, cx))
                .into_any_element();
        }
        let save = ui
            .action(
                "context-save-open",
                Icon::Plus,
                tr!("Save current setup"),
                Kind::Normal,
            )
            .debug_selector(|| "context-save-open".into())
            .track_focus(&self.save_focus.clone().tab_stop(!ui.modal));
        let save = match off {
            Some(why) => ui.off(save, why),
            None => {
                save.on_click(cx.listener(|this, _, _, cx| this.open_name(NameFor::Save, "", cx)))
            }
        };

        // The last operation is shown with its context, or alone if that is gone.
        let chosen = model::chosen_context(&s, self.context.as_deref());
        let reported = s.context_report.as_ref().map(|r| r.id.to_string());
        let there = |id: &String| s.contexts.iter().any(|c| c.id == *id);
        let gone = reported.as_ref().is_some_and(|id| !there(id));
        let last = model::context_report(&s, os)
            .filter(|_| gone || chosen.is_some_and(|c| Some(&c.id) == reported.as_ref()));
        let (alone, last) = if gone { (last, None) } else { (None, last) };
        let alone = alone.map(|last| result(ui, &last.title, &last).mt(px(18.)));
        let page = match chosen {
            Some(c) => div()
                .child(self.context_choice(ui, &s, &c.id, cx))
                .child(self.context_card(ui, c, last, &s, off, window, cx)),
            None => ui.card().p(px(20.)).child(ui.text(
                "contexts-none",
                tr!(
                    "No contexts yet. \u{201c}Save current setup\u{201d} keeps what this {kind} \
                     shows and plays and where its devices sit, to switch back to later.",
                    kind
                ),
            )),
        };
        div()
            .child(ui.header(tr!("Contexts"), None, [save.into_any_element()]))
            .children(busy)
            .child(page)
            .children(alone)
            .into_any_element()
    }

    /// "Save current setup": a name, what this device saves, and the devices that
    /// save their own setups with it. It takes the place of the contexts.
    fn save_form(
        &self,
        ui: &Ui,
        s: &Snapshot,
        off: Option<&'static str>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = ui.t;
        let os = std::env::consts::OS;
        let kind = model::device_kind(os);
        let form = model::save_form(s, &self.members, os);
        let field = self.name.as_ref().map(|edit| {
            let field = self.name_field(ui, "context-save", edit, window, cx);
            let error = edit.error.map(|why| {
                ui.text("context-save-error", why)
                    .mt(px(6.))
                    .text_size(ui.size(Type::Small))
                    .text_color(t.bad)
            });
            div()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().flex_none().text_color(t.muted).child(tr!("Name")))
                        .child(field.flex_1()),
                )
                .children(error)
        });
        let here = match &form {
            Some(form) => {
                let title = format!("{} · {}", s.device.name, tr!("This {kind}", kind));
                ui.item(true)
                    .child(ui.tile(Icon::Display, true))
                    .child(ui.words("save-here", title, form.here.clone(), Tone::Muted))
                    .child(ui.chip("save-here-chip", tr!("Included")))
            }
            None => div().py(px(12.)).child(ui.muted(
                "context-save-note",
                tr!(
                    "Saves this {kind}'s setup and asks every connected device to save its own.",
                    kind
                ),
            )),
        };
        let here_label = form
            .is_some()
            .then(|| ui.label("save-here-label", tr!("What this {kind} saves", kind)));
        let others = form.as_ref().map(|form| {
            let rows = form.members.iter().enumerate();
            div()
                .border_t_1()
                .border_color(t.line)
                .child(ui.label(
                    "save-members-label",
                    tr!("Also save and switch their own setups"),
                ))
                .children(rows.map(|(i, row)| self.member(ui, i == 0, row, cx)))
                .when(form.members.is_empty(), |d| {
                    d.child(
                        ui.muted("save-members-none", tr!("No other computer is connected."))
                            .pb(px(12.)),
                    )
                })
                .children(form.note.clone().map(|note| {
                    ui.text("save-members-note", note)
                        .px(px(16.))
                        .py(px(12.))
                        .mb(px(14.))
                        .rounded(ui.radius())
                        .bg(t.accent_soft)
                }))
        });
        let count = form.map(|form| {
            ui.words(
                "save-count",
                form.count,
                tr!("Other computers can decline. Camera use is never saved."),
                Tone::Muted,
            )
        });
        let send = ui
            .button("save-setup", tr!("Save setup"), Kind::Primary)
            .debug_selector(|| "save-setup".into());
        let send = match off {
            Some(why) => ui.off(send, why),
            None => send.on_click(cx.listener(|this, _, window, cx| this.submit_name(window, cx))),
        };
        let cancel = ui
            .button("save-cancel", tr!("Cancel"), Kind::Normal)
            .debug_selector(|| "save-cancel".into())
            .on_click(cx.listener(|this, _, window, cx| this.close_name(window, cx)));
        ui.group()
            .id("save-form")
            .role(Role::Form)
            .aria_label(tr!("Save current setup"))
            .border_color(t.link)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_name(window, cx);
                }
            }))
            .child(
                ui.heading("save-title", tr!("Save current setup"), 2)
                    .py(ui.pad(10.)),
            )
            .children(field)
            .children(here_label)
            .child(here)
            .children(others)
            .child(
                ui.item(false)
                    .children(count)
                    .child(buttons().child(cancel).child(send)),
            )
    }

    /// A device that can save with this one: the whole row is its checkbox.
    fn member(
        &self,
        ui: &Ui,
        first: bool,
        row: &model::MemberRow,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = ui.t;
        let id = row.id;
        let state: SharedString = row.full.clone().unwrap_or(row.detail.clone()).into();
        let key = format!("save-member-{id}");
        let tick = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.))
            .rounded(px(4.))
            .border_1()
            .border_color(if row.on { t.accent } else { t.muted })
            .when(row.on, |d| {
                d.bg(t.accent).child(ui.icon(Icon::Check, 15., t.accent_fg))
            });
        let tone = match row.connected {
            true => Tone::Muted,
            false => Tone::Warn,
        };
        ui.item(first)
            .id(eid(key.clone()))
            .debug_selector(|| key.clone())
            .role(Role::CheckBox)
            .aria_label(SharedString::from(row.name.clone()))
            .aria_description(state.clone())
            .aria_toggled(match row.on {
                true => Toggled::True,
                false => Toggled::False,
            })
            .focusable()
            .tab_stop(!ui.modal)
            .focus_visible(ui.ring())
            .child(ui.tile(device_icon(&row.name), false))
            .child(ui.words(&key, row.name.clone(), state, tone))
            .child(tick)
            .map(|d| match row.full.is_some() {
                true => d.opacity(0.5).cursor_default(),
                false => d
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.members.contains(&id) {
                            this.members.push(id);
                        } else {
                            this.members.retain(|m| *m != id);
                        }
                        cx.notify();
                    })),
            })
    }

    /// The contexts beside each other, or as a list of many or long names, and
    /// whose part of them this is. Choosing one only shows it.
    fn context_choice(&self, ui: &Ui, s: &Snapshot, chosen: &str, cx: &Context<Self>) -> Div {
        let choices = model::context_choices(s);
        let here = format!(
            "{} · {}",
            s.device.name,
            model::platform_label(&s.device.platform)
        );
        let wide = |c: char| if c < '\u{1100}' { 7.6 } else { 14. };
        let width = |text: &str| text.chars().map(wide).sum::<f32>() + 28.;
        let beside: f32 = choices.iter().map(|(_, label)| width(label)).sum();
        let list = choices.len() > BESIDE || beside > ui.text_room();
        // A list fills the page, in as many columns as fit.
        let columns = ui.columns(230.) as f32;
        let column = (ui.page_width() - 8. - 4. * (columns - 1.)) / columns;
        let choices = choices.into_iter().map(|(id, label)| {
            let on = id == chosen;
            ui.segment(eid(format!("context-choice-{id}")), label, on)
                .debug_selector(|| format!("context-choice-{id}"))
                .when(list, |d| d.w(px(column.floor())).justify_start())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.context = Some(id.clone());
                    this.close_context_parts();
                    cx.notify();
                }))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .mb(px(12.))
            .child(
                ui.segments("context-choice", tr!("Contexts"))
                    .when(list, |d| d.w_full())
                    .children(choices),
            )
            .child(ui.muted("context-here", here))
    }

    /// Closes what is open about a context: it belongs to the one before.
    pub(super) fn close_context_parts(&mut self) {
        self.context_more = None;
        self.confirm_delete = None;
        self.action_chooser = None;
        self.name = None;
    }

    /// The chosen context: the button that switches, what the last operation
    /// did, the monitors as it leaves them, what changes and runs here, whom it
    /// asks, and folded under it everything it holds.
    #[allow(clippy::too_many_arguments)]
    fn context_card(
        &self,
        ui: &Ui,
        info: &ContextInfo,
        last: Option<model::LastResult>,
        s: &Snapshot,
        off: Option<&'static str>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let t = ui.t;
        let os = std::env::consts::OS;
        let live = self.store.read(cx).live().is_some();
        let c = model::context_card(s, info, os);
        let preview = model::context_preview(s, info, os);
        // By its ID: another one has buttons of its own.
        let key = format!("context-{}", c.id);

        let style = match c.active {
            true => Kind::Normal,
            false => Kind::Primary,
        };
        let switch = c.switch();
        let button = ui
            .button(eid(format!("{key}-switch")), c.switch_label.clone(), style)
            .debug_selector(|| "context-switch".into());
        let button = match off {
            Some(why) => ui.off(button, why),
            None => {
                button.on_click(cx.listener(move |this, _, _, cx| this.send(switch.clone(), cx)))
            }
        };
        let open = self.context_more.as_ref() == Some(&c.id);
        let id = c.id.clone();
        let more = ui
            .icon_button(
                eid(format!("{key}-more")),
                Icon::More,
                tr!("More for {name}", name = c.name),
            )
            .debug_selector(|| "context-more".into())
            .aria_expanded(open)
            .track_focus(&self.more_focus.clone().tab_stop(!ui.modal))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.close_context_parts();
                this.context_more = (!open).then(|| id.clone());
                cx.notify();
            }));
        let top = ui
            .item(true)
            .child(ui.tile(Icon::Layers, c.active))
            .child(ui.words(&key, c.name.clone(), c.state.clone(), Tone::Muted))
            .child(
                div()
                    .flex()
                    .items_center()
                    .max_w_full()
                    .gap(px(4.))
                    .child(button.flex_shrink_1().min_w(px(0.)))
                    .child(more),
            );
        let more = open.then(|| self.context_more_panel(ui, &key, &c, off, window, cx));
        let last = last.map(|last| result(ui, &last.headline, &last).mb(px(14.)));

        let drawing = preview.as_ref().map(|p| match s.local_screens.is_empty() {
            true => ui.muted(
                "no-monitors",
                tr!(
                    "This {kind} reported no monitors.",
                    kind = model::device_kind(os)
                ),
            ),
            false => {
                let width = ui.page_width() - 2. * ui.group_pad() - 2.;
                let height = (width / 5.2)
                    .min(ui.window.height * 0.3)
                    .clamp(HEIGHT.0, HEIGHT.1);
                let stacked = |p: &PeerInfo| matches!(p.placement, Some(Side::Above | Side::Below));
                let height = match p.desk.peers.iter().any(stacked) {
                    true => height + TALLER,
                    false => height,
                };
                self.drawing(ui, &p.desk, width, height)
            }
        });
        let mut rows: Vec<Div> = Vec::new();
        let row = |first: bool, icon: Icon, live: bool, id: &str, title, detail, tone| {
            ui.item(first).child(ui.tile(icon, live)).child(ui.words(
                &format!("{key}-{id}"),
                title,
                detail,
                tone,
            ))
        };
        for (i, change) in preview.iter().flat_map(|p| &p.changes).enumerate() {
            let icon = match change.of {
                Difference::Place { .. } => Icon::Arrangement,
                Difference::KeyMap { .. } => Icon::Keyboard,
                Difference::View { .. } => Icon::Display,
                Difference::Sound { to: None, .. } => Icon::Muted,
                Difference::Sound {
                    source: AudioSource::Microphone,
                    ..
                } => Icon::Microphone,
                Difference::Sound { .. } => Icon::Volume,
                Difference::Clipboard { .. } => Icon::Clipboard,
                Difference::Quiet { .. } => Icon::Moon,
            };
            let keep = change.keep.clone().map(|(label, command)| {
                let waits = self.store.read(cx).is_waiting(&command);
                let keep = ui
                    .button(eid(format!("{key}-keep-{i}")), label, Kind::Link)
                    .debug_selector(|| "context-keep".into())
                    .aria_description(tr!("Saves this volume here and changes nothing else"));
                match (live, waits) {
                    (false, _) => ui.off(keep, tr!("The background service is not connected")),
                    (_, true) => ui.off(keep, i18n::text(super::devices::WAITING)),
                    _ => keep.on_click(
                        cx.listener(move |this, _, _, cx| this.send(command.clone(), cx)),
                    ),
                }
            });
            let (title, detail) = (change.title.clone(), change.detail.clone());
            let id = format!("change-{i}");
            rows.push(
                row(rows.is_empty(), icon, true, &id, title, detail, Tone::Muted).children(keep),
            );
        }
        for (i, missing) in preview.iter().flat_map(|p| &p.missing).enumerate() {
            let (title, why) = (missing.title.clone(), missing.why.clone());
            let id = format!("missing-{i}");
            rows.push(row(
                rows.is_empty(),
                Icon::Warning,
                false,
                &id,
                title,
                why,
                Tone::Warn,
            ));
        }
        let label = match (&preview, c.active) {
            (None, _) => tr!("On this {kind}", kind = model::device_kind(os)),
            (Some(_), true) => tr!("Compared with {name}", name = c.name),
            (Some(_), false) => tr!("What will change here").into(),
        };
        // An older service says only what the context holds.
        let items = preview.is_none().then(|| self.context_items(ui, &key, &c));
        let nothing = (preview.is_some() && !c.active && rows.is_empty()).then(|| {
            ui.muted(eid(format!("{key}-nothing")), tr!("Nothing to change"))
                .pb(px(8.))
        });
        if !info.actions.is_empty() {
            let (words, cannot) = model::actions_in_words(s, info);
            let title = match c.active {
                true => tr!("Actions will run again"),
                false => tr!("After the layout changes"),
            };
            let cannot = cannot.into_iter().enumerate().map(|(i, why)| {
                ui.muted(eid(format!("{key}-runs-cannot-{i}")), why)
                    .w_full()
                    // Under the words, not under the tile.
                    .pl(px(48.))
                    .text_color(t.warn)
            });
            let title = title.to_string();
            let run = row(
                rows.is_empty(),
                Icon::Sliders,
                false,
                "runs",
                title,
                words,
                Tone::Muted,
            );
            rows.push(run.children(cannot));
        }
        for (i, d) in c.devices.iter().enumerate() {
            let (name, part) = (d.name.clone(), d.part.clone());
            let id = format!("asked-{i}");
            let member = row(
                rows.is_empty(),
                device_icon(&d.name),
                false,
                &id,
                name,
                part,
                Tone::Muted,
            );
            let state = ui.muted(
                eid(format!("{key}-asked-{i}-state")),
                connected_word(d.connected),
            );
            rows.push(
                member.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(7.))
                        .child(ui.dot(d.connected))
                        .child(state),
                ),
            );
        }
        let label = (items.is_some() || nothing.is_some() || !rows.is_empty())
            .then(|| ui.label(eid(format!("{key}-changes")), label));
        let (head, open) = self.fold(
            ui,
            format!("context-{}", c.id),
            tr!("Saved settings and actions"),
            cx,
        );
        let listed = preview.is_some();
        let details = open.then(|| self.context_details(ui, &key, &c, s, live, listed, window, cx));
        ui.group()
            .border_color(t.link)
            .child(top)
            .children(more)
            .children(last)
            .children(drawing)
            .children(label)
            .children(items)
            .children(nothing)
            .children(rows)
            .child(
                div()
                    .border_t_1()
                    .border_color(t.line)
                    .child(head)
                    .children(details),
            )
    }

    /// What changes the context itself: saving over it, its name, deleting it.
    fn context_more_panel(
        &self,
        ui: &Ui,
        key: &str,
        c: &model::ContextCard,
        off: Option<&'static str>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        type Act = Box<dyn Fn(&mut MainWindow, &mut Context<MainWindow>)>;
        let button = |what: &str, label: &str, kind, act: Act| {
            let button = ui
                .button(eid(format!("{key}-{what}")), label.to_string(), kind)
                .debug_selector(|| format!("context-{what}"))
                .aria_label(i18n::labeled(label, &c.name));
            match off {
                Some(why) => ui.off(button, why),
                None => button.on_click(cx.listener(move |this, _, _, cx| act(this, cx))),
            }
        };
        let update = c.update();
        let update = button(
            "update",
            tr!("Update"),
            Kind::Normal,
            Box::new(move |this, cx| this.send(update.clone(), cx)),
        );
        let (id, name) = (c.id.clone(), c.name.clone());
        let rename = button(
            "rename",
            tr!("Rename"),
            Kind::Normal,
            Box::new(move |this, cx| this.open_name(NameFor::Rename(id.clone()), &name, cx)),
        );
        let id = c.id.clone();
        let delete = button(
            "delete",
            tr!("Delete"),
            Kind::Danger,
            Box::new(move |this, cx| {
                this.confirm_delete = Some(id.clone());
                this.name = None;
                cx.notify();
            }),
        );
        let close = ui
            .button(eid(format!("{key}-more-close")), tr!("Close"), Kind::Link)
            .debug_selector(|| "context-more-close".into())
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_context_parts();
                window.focus(&this.more_focus, cx);
                cx.notify();
            }));
        let renaming = matches!(
            self.name.as_ref(),
            Some(NameEdit { name_for: EditFor::Line(NameFor::Rename(r)), .. }) if *r == c.id
        );
        let field = format!("{key}-rename-field");
        let renaming =
            renaming.then(|| self.name_row(ui, &field, tr!("Rename"), off.is_none(), window, cx));
        let confirm = (self.confirm_delete.as_ref() == Some(&c.id)).then(|| {
            let delete = c.delete();
            let yes = button(
                "delete-confirm",
                tr!("Delete"),
                Kind::Danger,
                Box::new(move |this, cx| {
                    this.confirm_delete = None;
                    this.send(delete.clone(), cx);
                }),
            );
            let no = ui
                .button(
                    eid(format!("{key}-delete-cancel")),
                    tr!("Cancel"),
                    Kind::Normal,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.confirm_delete = None;
                    window.focus(&this.more_focus, cx);
                    cx.notify();
                }));
            buttons()
                .child(ui.text(
                    eid(format!("{key}-delete-question")),
                    tr!("Delete {name} on every device?", name = c.name),
                ))
                .child(yes)
                .child(no)
        });
        let title = tr!("Update from current setup");
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(16.))
            .py(px(12.))
            .mb(px(14.))
            .rounded(ui.radius())
            .bg(ui.t.accent_soft)
            .child(
                div()
                    .child(ui.heading(eid(format!("{key}-update-title")), title, 3))
                    .child(ui.text(eid(format!("{key}-update-note")), c.update_note.clone())),
            )
            .child(
                buttons()
                    .child(update)
                    .child(rename)
                    .child(delete)
                    .child(close),
            )
            .children(renaming)
            .children(confirm)
    }

    /// What the context sets on this device, item by item, with the live state
    /// of what shows and plays.
    fn context_items(&self, ui: &Ui, key: &str, c: &model::ContextCard) -> Div {
        div()
            .children(c.items.iter().enumerate().map(|(i, item)| {
                ui.item(i == 0)
                    .py(ui.pad(7.))
                    .child(
                        ui.text(eid(format!("{key}-item-{i}")), item.text.clone())
                            .flex_1()
                            .min_w(px(0.)),
                    )
                    .when_some(item.state.clone(), |d, state| {
                        let tone = if item.running { Tone::Ok } else { Tone::Warn };
                        d.child(
                            ui.muted(eid(format!("{key}-item-{i}-state")), state)
                                .max_w(gpui::relative(0.45))
                                .text_right()
                                .text_color(ui.tone(tone)),
                        )
                    })
            }))
            .when(c.items.is_empty(), |d| {
                d.child(ui.muted(
                    eid(format!("{key}-no-items")),
                    tr!("Nothing: switching to it removes everything set here."),
                ))
            })
    }

    /// Everything a context holds: with `items` what it sets on this device, the
    /// clipboard, the devices it names, its actions and the
    /// quiet switch.
    #[allow(clippy::too_many_arguments)]
    fn context_details(
        &self,
        ui: &Ui,
        key: &str,
        c: &model::ContextCard,
        s: &Snapshot,
        live: bool,
        items: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let t = ui.t;
        let kind = model::device_kind(std::env::consts::OS);
        let row = |i: usize| ui.item(i == 0).py(ui.pad(7.));
        let label = ui.label(
            eid(format!("{key}-items-label")),
            tr!("On this {kind}", kind),
        );
        let items = items.then(|| {
            div()
                .child(label.mt(px(4.)))
                .child(self.context_items(ui, key, c))
        });
        let clipboard = div().children(c.clipboard.iter().enumerate().map(|(i, r)| {
            let off = r.locked || !live;
            let switch = ui
                .switch(
                    eid(format!("{key}-clipboard-{i}")),
                    r.title.clone(),
                    r.detail.clone(),
                    r.on,
                    off,
                )
                .when(!off, |d| {
                    let command = r.command.clone();
                    d.on_click(cx.listener(move |this, _, _, cx| this.send(command.clone(), cx)))
                });
            row(i)
                .child(ui.words(
                    &format!("{key}-clipboard-{i}"),
                    r.title.clone(),
                    r.detail.clone(),
                    Tone::Muted,
                ))
                .child(switch)
        }));
        let devices = div()
            .children(c.devices.iter().enumerate().map(|(i, d)| {
                let forget = d.forget.clone();
                let status = connected_word(d.connected);
                row(i)
                    .child(ui.icon(device_icon(&d.name), 18., t.muted))
                    .child(ui.words(
                        &format!("{key}-member-{i}"),
                        d.name.clone(),
                        status,
                        Tone::Muted,
                    ))
                    .child(
                        ui.button(
                            eid(format!("{key}-forget-{i}")),
                            tr!("Remove"),
                            Kind::Normal,
                        )
                        .aria_label(tr!(
                            "Remove {name} from {context}",
                            name = d.name,
                            context = c.name
                        ))
                        .when(live, |b| {
                            b.on_click(
                                cx.listener(move |this, _, _, cx| this.send(forget.clone(), cx)),
                            )
                        }),
                    )
            }))
            .when(c.devices.is_empty(), |d| {
                d.child(ui.muted(eid(format!("{key}-no-members")), tr!("No other devices.")))
            });
        div()
            .pb(px(12.))
            .children(items)
            .child(ui.label(
                eid(format!("{key}-clipboard-label")),
                tr!("Clipboard while active"),
            ))
            .child(clipboard)
            .child(ui.label(eid(format!("{key}-devices-label")), tr!("Devices")))
            .child(devices)
            .child(self.actions_section(ui, key, c, s, live, window, cx))
    }

    /// "Actions on this PC" of an open card: the numbered actions with
    /// Remove, the three ways to add one (each locked with the reason where
    /// this OS cannot), the Arguments field or the open chooser, and the
    /// quiet switch.
    #[allow(clippy::too_many_arguments)]
    fn actions_section(
        &self,
        ui: &Ui,
        key: &str,
        c: &model::ContextCard,
        s: &Snapshot,
        live: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let t = ui.t;
        let kind = model::device_kind(std::env::consts::OS);
        let row = |i: usize| ui.item(i == 0).py(ui.pad(7.));
        let actions = div()
            .children(c.actions.iter().enumerate().map(|(i, a)| {
                let remove = a.remove.clone();
                row(i)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .child(ui.text(eid(format!("{key}-action-{i}")), a.text.clone()))
                            .when_some(a.cannot.clone(), |d, why| {
                                d.child(
                                    ui.muted(eid(format!("{key}-action-{i}-cannot")), why)
                                        .text_color(t.warn),
                                )
                            }),
                    )
                    .child(
                        ui.button(
                            eid(format!("{key}-action-{i}-remove")),
                            tr!("Remove"),
                            Kind::Normal,
                        )
                        .aria_label(tr!(
                            "Remove action {n} from {context}",
                            n = i + 1,
                            context = c.name
                        ))
                        .when(live, |b| {
                            b.on_click(
                                cx.listener(move |this, _, _, cx| this.send(remove.clone(), cx)),
                            )
                        }),
                    )
            }))
            .when(c.actions.is_empty(), |d| {
                d.child(ui.muted(
                    eid(format!("{key}-no-actions")),
                    tr!(
                        "None. They run after the setup, in order, on this {kind} only.",
                        kind
                    ),
                ))
            });

        let can = &s.desktop;
        let id = c.id.clone();
        let add = |what: &str, label: &str, why: &Option<String>| {
            let locked = why.is_some() || !live;
            ui.button(
                eid(format!("{key}-add-{what}")),
                label.to_string(),
                Kind::Normal,
            )
            .aria_label(SharedString::from(format!("{label} {}", c.name)))
            .when_some(model::reason(why), |b, why| b.aria_description(why))
            .when(locked, |b| b.opacity(0.5))
        };
        let open_app = add("launch", tr!("Open an app…"), &can.launch).when(
            can.launch.is_none() && live,
            |b| {
                let id = id.clone();
                b.on_click(cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    this.choose_program(cx, move |this, path, cx| {
                        match model::launch_field(&id, &path) {
                            Ok(field) => this.open_name(field, "", cx),
                            Err(why) => this.send_or_refuse(Err(why), cx),
                        }
                    })
                }))
            },
        );
        let first_program = c.programs.first().map(PathBuf::from);
        let place = add("place", tr!("Place an app's windows…"), &can.place).when(
            can.place.is_none() && live,
            |b| {
                let id = id.clone();
                b.on_click(cx.listener(move |this, _, _, cx| {
                    let chooser = ActionChooser::Place {
                        program: first_program.clone(),
                        screen: 1,
                        area: Area::Full,
                    };
                    this.action_chooser = Some((id.clone(), chooser));
                    cx.notify();
                }))
            },
        );
        let first_monitor = s.monitors.first().map(|m| m.key.clone());
        let input = add("input", tr!("Switch a monitor's input…"), &can.monitors).when(
            can.monitors.is_none() && live,
            |b| {
                let id = id.clone();
                b.on_click(cx.listener(move |this, _, _, cx| {
                    let chooser = ActionChooser::Input {
                        monitor: first_monitor.clone(),
                        input: None,
                    };
                    this.action_chooser = Some((id.clone(), chooser));
                    cx.notify();
                }))
            },
        );
        let reasons = [
            (tr!("Open an app"), &can.launch),
            (tr!("Place an app's windows"), &can.place),
            (tr!("Switch a monitor's input"), &can.monitors),
        ];
        let reasons = reasons
            .into_iter()
            .enumerate()
            .filter_map(|(i, (what, why))| {
                let why = model::reason(why)?;
                Some(ui.muted(eid(format!("{key}-cannot-{i}")), i18n::labeled(what, &why)))
            });
        let chooser = match &self.action_chooser {
            Some((open, chooser)) if *open == c.id => {
                Some(self.action_chooser_card(ui, key, c, chooser.clone(), s, live, cx))
            }
            _ => None,
        };
        // The Arguments field of a program just chosen with tr!("Open an app…").
        let arguments = match self.name.as_ref().map(|n| &n.name_for) {
            Some(EditFor::Line(NameFor::Launch { id, program })) if *id == c.id => {
                let file = Path::new(program)
                    .file_name()
                    .map_or_else(|| program.clone(), |n| n.to_string_lossy().into_owned());
                let field = self.name_row(
                    ui,
                    &format!("{key}-arguments"),
                    tr!("Add"),
                    live,
                    window,
                    cx,
                );
                Some(
                    div()
                        .mt(px(12.))
                        .p(px(14.))
                        .rounded(ui.radius())
                        .border_1()
                        .border_color(t.line)
                        .bg(t.bg)
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(ui.heading(
                            eid(format!("{key}-arguments-title")),
                            tr!("Open {file}", file),
                            3,
                        ))
                        .child(ui.muted(eid(format!("{key}-arguments-path")), program.clone()))
                        .child(field),
                )
            }
            _ => None,
        };

        let q = &c.quiet;
        let quiet_switch = ui
            .switch(
                eid(format!("{key}-quiet")),
                q.title.clone(),
                q.detail.clone(),
                q.on,
                q.locked,
            )
            .when(live && !q.locked, |d| {
                let command = q.command.clone();
                d.on_click(cx.listener(move |this, _, _, cx| this.send(command.clone(), cx)))
            });
        let quiet = row(0)
            .child(ui.words(
                &format!("{key}-quiet"),
                q.title.clone(),
                q.detail.clone(),
                Tone::Muted,
            ))
            .child(quiet_switch);

        div()
            .flex()
            .flex_col()
            .child(ui.label(
                eid(format!("{key}-actions-label")),
                tr!("Actions on this {kind}", kind),
            ))
            .child(actions)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .mt(px(8.))
                    .child(open_app)
                    .child(place)
                    .child(input),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .mt(px(6.))
                    .children(reasons),
            )
            .children(arguments)
            .children(chooser)
            .child(ui.label(eid(format!("{key}-quiet-label")), tr!("Notifications")))
            .child(quiet)
    }

    /// The open "Place an app's windows…" or "Switch a monitor's input…".
    #[allow(clippy::too_many_arguments)]
    fn action_chooser_card(
        &self,
        ui: &Ui,
        key: &str,
        c: &model::ContextCard,
        chooser: ActionChooser,
        s: &Snapshot,
        live: bool,
        cx: &Context<Self>,
    ) -> Div {
        let t = ui.t;
        let id = c.id.clone();
        let (title, rows, command): (&str, Vec<Div>, Option<Result<Command, &'static str>>) =
            match chooser {
                ActionChooser::Place {
                    program,
                    screen,
                    area,
                } => {
                    let mut programs: Vec<PathBuf> = c.programs.iter().map(PathBuf::from).collect();
                    if let Some(p) = program.as_ref().filter(|p| !programs.contains(p)) {
                        programs.push(p.clone());
                    }
                    let apps = ui
                        .segments(eid(format!("{key}-place-app")), tr!("App"))
                        .children(programs.into_iter().enumerate().map(|(i, p)| {
                            let label = p.file_name().map_or_else(
                                || p.display().to_string(),
                                |n| n.to_string_lossy().into_owned(),
                            );
                            let on = program.as_ref() == Some(&p);
                            ui.segment(eid(format!("{key}-place-app-{i}")), label, on)
                                .aria_description(SharedString::from(p.display().to_string()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let p = p.clone();
                                    this.edit_action_chooser(cx, |c| {
                                        if let ActionChooser::Place { program, .. } = c {
                                            *program = Some(p);
                                        }
                                    })
                                }))
                        }))
                        .child(
                            ui.segment(eid(format!("{key}-place-other")), tr!("Other app…"), false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.choose_program(cx, |this, path, cx| {
                                        this.edit_action_chooser(cx, |c| {
                                            if let ActionChooser::Place { program, .. } = c {
                                                *program = Some(path);
                                            }
                                        })
                                    })
                                })),
                        );
                    let screens = ui
                        .segments(eid(format!("{key}-place-screen")), tr!("Monitor"))
                        .children(model::place_screens(s).into_iter().enumerate().map(
                            |(i, label)| {
                                let n = i + 1;
                                ui.segment(
                                    eid(format!("{key}-place-screen-{n}")),
                                    label,
                                    screen == n,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.edit_action_chooser(cx, |c| {
                                            if let ActionChooser::Place { screen, .. } = c {
                                                *screen = n;
                                            }
                                        })
                                    },
                                ))
                            },
                        ));
                    let areas = ui
                        .segments(eid(format!("{key}-place-area")), tr!("Where"))
                        .children(
                            [
                                (Area::Full, tr!("Whole screen")),
                                (Area::Left, tr!("Left half")),
                                (Area::Right, tr!("Right half")),
                            ]
                            .into_iter()
                            .map(|(a, label)| {
                                ui.segment(eid(format!("{key}-place-area-{a:?}")), label, area == a)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.edit_action_chooser(cx, |c| {
                                            if let ActionChooser::Place { area, .. } = c {
                                                *area = a;
                                            }
                                        })
                                    }))
                            }),
                        );
                    let command = program
                        .as_ref()
                        .map(|p| model::place_command(&id, p, screen, area));
                    let rows = vec![
                        ui.field(tr!("App"), apps),
                        ui.field(tr!("Monitor"), screens),
                        ui.field(tr!("Where"), areas),
                    ];
                    (tr!("Place an app's windows"), rows, command)
                }
                ActionChooser::Input { monitor, input } => {
                    let store = self.store.read(cx);
                    let finding = store.finding_monitors;
                    let note = model::monitors_note(s, finding, store.monitors_error.as_deref());
                    let find = ui
                        .button(
                            eid(format!("{key}-find")),
                            tr!("Find monitors"),
                            Kind::Normal,
                        )
                        .aria_description(tr!("Asks each monitor over DDC/CI; takes a few seconds"))
                        .when(finding || !live, |b| b.opacity(0.5))
                        .when(!finding && live, |b| {
                            b.on_click(
                                cx.listener(|this, _, _, cx| this.send(Command::FindMonitors, cx)),
                            )
                        });
                    let mut rows = vec![
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(12.))
                            .child(find)
                            .when_some(note, |d, note| {
                                d.child(ui.muted(eid(format!("{key}-monitors-note")), note))
                            }),
                    ];
                    let monitors = model::monitor_rows(s);
                    let chosen = monitors.iter().find(|m| monitor.as_ref() == Some(&m.key));
                    if !monitors.is_empty() {
                        let list = ui
                            .segments(eid(format!("{key}-input-monitor")), tr!("Monitor"))
                            .children(monitors.iter().enumerate().map(|(i, m)| {
                                let monitor_key = m.key.clone();
                                let on = chosen.is_some_and(|c| c.key == m.key);
                                ui.segment(
                                    eid(format!("{key}-input-monitor-{i}")),
                                    m.name.clone(),
                                    on,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let k = monitor_key.clone();
                                        this.edit_action_chooser(cx, |c| {
                                            if let ActionChooser::Input { monitor, input } = c {
                                                *monitor = Some(k);
                                                *input = None;
                                            }
                                        })
                                    },
                                ))
                            }));
                        rows.push(ui.field(tr!("Monitor"), list));
                    }
                    if let Some(m) = chosen {
                        // What the monitor lists first, then the standard
                        // inputs it does not list; one choice across both.
                        let group = |what: &str, label: &str, list: &[(u16, String)]| {
                            ui.segments(eid(format!("{key}-input-{what}")), label.to_string())
                                // Wraps within the chooser instead of running past it.
                                .flex_shrink(1.)
                                .min_w(px(0.))
                                .children(list.iter().map(|(value, name)| {
                                    let value = *value;
                                    ui.segment(
                                        eid(format!("{key}-input-{what}-{value}")),
                                        name.clone(),
                                        input == Some(value),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.edit_action_chooser(cx, |c| {
                                                if let ActionChooser::Input { input, .. } = c {
                                                    *input = Some(value);
                                                }
                                            })
                                        },
                                    ))
                                }))
                        };
                        let listed = match m.inputs.is_empty() {
                            true => ui
                                .muted(
                                    eid(format!("{key}-input-none")),
                                    tr!("This monitor lists no inputs."),
                                )
                                .into_any_element(),
                            false => group("value", tr!("Input"), &m.inputs).into_any_element(),
                        };
                        let other = group("other", tr!("Other inputs"), &m.other_inputs);
                        rows.push(ui.field(tr!("Input"), listed));
                        if !m.other_inputs.is_empty() {
                            rows.push(ui.field(tr!("Other inputs"), other));
                        }
                        rows.push(ui.field(
                            "",
                            ui.muted(eid(format!("{key}-input-now")), m.current.clone()),
                        ));
                    }
                    let command = chosen
                        .zip(input)
                        .map(|(m, value)| model::input_command(&id, &m.key, value));
                    (tr!("Switch a monitor's input"), rows, command)
                }
            };
        let ready = command.is_some() && live;
        let add = ui
            .button(eid(format!("{key}-chooser-add")), tr!("Add"), Kind::Primary)
            .when(!ready, |b| b.opacity(0.5))
            .when_some(command.filter(|_| live), |b, command| {
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.action_chooser = None;
                    this.send_or_refuse(command.clone(), cx);
                }))
            });
        let cancel = ui
            .button(
                eid(format!("{key}-chooser-cancel")),
                tr!("Cancel"),
                Kind::Normal,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.action_chooser = None;
                cx.notify();
            }));
        div()
            .mt(px(12.))
            .p(px(14.))
            .rounded(ui.radius())
            .border_1()
            .border_color(t.line)
            .bg(t.bg)
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(ui.heading(eid(format!("{key}-chooser-title")), title, 3))
            .children(rows)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(10.))
                    .child(add)
                    .child(cancel),
            )
    }
}

/// Buttons in a row that wraps.
fn buttons() -> Div {
    div().flex().flex_wrap().items_center().gap(px(8.))
}

/// The last operation: what this device did, then a line per device with what
/// failed and why, and how to prepare one that has no part.
fn result(ui: &Ui, headline: &str, last: &model::LastResult) -> Div {
    let t = ui.t;
    let (ground, ink) = match last.warn {
        true => (t.warn_soft, t.warn),
        false => (t.side, t.ok),
    };
    let line = |id: String, text: String| {
        ui.text(eid(id), text)
            .mt(px(3.))
            .text_size(ui.size(Type::Small))
            .text_color(if last.warn { t.warn } else { t.fg })
    };
    let rows = last.rows.iter().enumerate().flat_map(|(i, r)| {
        let failures = r.failures.iter().enumerate();
        let mut lines = vec![line(
            format!("report-{i}"),
            i18n::labeled(&r.who, &r.summary),
        )];
        lines.extend(failures.map(|(k, failure)| {
            line(format!("report-{i}-failed-{k}"), failure.clone()).pl(px(14.))
        }));
        lines.extend(
            r.hint
                .clone()
                .map(|hint| line(format!("report-{i}-hint"), hint).pl(px(14.))),
        );
        lines
    });
    let text: SharedString = headline.to_string().into();
    div()
        .px(px(16.))
        .py(px(12.))
        .rounded(ui.radius())
        .bg(ground)
        .child(
            div()
                .id("report")
                .debug_selector(|| "report".into())
                .role(Role::Status)
                .aria_label(text.clone())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(text),
        )
        .children(rows)
}
