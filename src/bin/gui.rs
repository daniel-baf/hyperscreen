//! Native GTK4/libadwaita window for hyperscreen. Talks to the daemon over the same socket as the CLI.

use adw::prelude::*;
use gtk::glib;
use hyperscreen::color::{MAX_BRIGHTNESS, MAX_TEMP, MIN_BRIGHTNESS, MIN_TEMP};
use hyperscreen::config::{Config, SlotPatch};
use hyperscreen::ipc::{call, Request, Status};
use hyperscreen::schedule::{Slot, TimeOfDay};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const APP_ID: &str = "dev.hyperscreen.Hyperscreen";

struct Ui {
    window: adw::ApplicationWindow,
    banner: adw::Banner,
    enabled: adw::SwitchRow,
    brightness: gtk::Scale,
    temperature: gtk::Scale,
    follow: gtk::Button,
    follow_row: adw::ActionRow,
    slots_group: adw::PreferencesGroup,
    slot_rows: RefCell<Vec<gtk::Widget>>,
    /// Set while the UI is being updated from the daemon, so widget handlers do not echo it back.
    updating: Cell<bool>,
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build);
    app.run()
}

fn start_daemon() {
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("hyperscreen")));
    let cmd = exe
        .filter(|p| p.exists())
        .unwrap_or_else(|| "hyperscreen".into());
    let _ = std::process::Command::new(cmd)
        .arg("daemon")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

fn scale(min: u32, max: u32, step: u32) -> gtk::Scale {
    let s = gtk::Scale::with_range(
        gtk::Orientation::Horizontal,
        min as f64,
        max as f64,
        step as f64,
    );
    s.set_hexpand(true);
    s.set_width_request(220);
    s.set_valign(gtk::Align::Center);
    s.set_draw_value(true);
    s.set_value_pos(gtk::PositionType::Right);
    s
}

fn scale_row(title: &str, icon: &str, scale: &gtk::Scale) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).build();
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row.add_suffix(scale);
    row
}

fn build(app: &adw::Application) {
    let banner = adw::Banner::builder().button_label("Start").build();
    let enabled = adw::SwitchRow::builder().title("Screen filter").build();
    let brightness = scale(MIN_BRIGHTNESS as u32, MAX_BRIGHTNESS as u32, 1);
    brightness.set_format_value_func(|_, v| format!("{v:.0}%"));
    let temperature = scale(MIN_TEMP, MAX_TEMP, 50);
    temperature.set_format_value_func(|_, v| format!("{v:.0}K"));
    temperature.add_mark(6500.0, gtk::PositionType::Bottom, Some("neutral"));
    let follow = gtk::Button::builder()
        .label("Follow schedule")
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .build();

    let screen = adw::PreferencesGroup::builder().title("Screen").build();
    screen.add(&enabled);
    screen.add(&scale_row(
        "Brightness",
        "display-brightness-symbolic",
        &brightness,
    ));
    screen.add(&scale_row(
        "Temperature",
        "weather-clear-night-symbolic",
        &temperature,
    ));
    let follow_row = adw::ActionRow::builder()
        .title("Manual override")
        .subtitle("Ignoring the schedule until you go back")
        .build();
    follow_row.add_suffix(&follow);
    follow_row.set_visible(false);
    screen.add(&follow_row);

    let add_btn = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add time slot")
        .css_classes(["flat"])
        .valign(gtk::Align::Center)
        .build();
    let slots_group = adw::PreferencesGroup::builder()
        .title("Schedule")
        .description("The filter is on inside these time slots and neutral outside them.")
        .header_suffix(&add_btn)
        .build();

    let page = adw::PreferencesPage::new();
    page.add(&screen);
    page.add(&slots_group);

    let header = adw::HeaderBar::new();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&banner);
    toolbar.set_content(Some(&page));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Hyperscreen")
        .default_width(480)
        .default_height(680)
        .content(&toolbar)
        .build();

    let ui = Rc::new(Ui {
        window,
        banner,
        enabled,
        brightness,
        temperature,
        follow,
        follow_row,
        slots_group,
        slot_rows: RefCell::new(vec![]),
        updating: Cell::new(false),
    });

    ui.banner.connect_button_clicked(|b| {
        start_daemon();
        b.set_revealed(false);
    });
    ui.enabled.connect_active_notify(glib::clone!(
        #[strong]
        ui,
        move |row| {
            if !ui.updating.get() {
                send(
                    &ui,
                    if row.is_active() {
                        Request::Auto
                    } else {
                        Request::Off
                    },
                );
            }
        }
    ));
    let on_scale = glib::clone!(
        #[strong]
        ui,
        move |_: &gtk::Scale| {
            if !ui.updating.get() {
                send(
                    &ui,
                    Request::Set {
                        temperature: Some(ui.temperature.value() as u32),
                        brightness: Some(ui.brightness.value() as u8),
                    },
                );
            }
        }
    );
    ui.brightness.connect_value_changed(on_scale.clone());
    ui.temperature.connect_value_changed(on_scale);
    ui.follow.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |_| send(&ui, Request::Auto)
    ));
    add_btn.connect_clicked(glib::clone!(
        #[strong]
        ui,
        move |_| slot_dialog(&ui, None)
    ));

    rebuild_slots(&ui);
    if call(&Request::Status).is_err() {
        // Nobody is driving the screen yet: bring the daemon up and re-check shortly.
        start_daemon();
        glib::timeout_add_local_once(
            std::time::Duration::from_millis(600),
            glib::clone!(
                #[strong]
                ui,
                move || refresh(&ui)
            ),
        );
    }
    refresh(&ui);
    glib::timeout_add_seconds_local(
        2,
        glib::clone!(
            #[strong]
            ui,
            move || {
                refresh(&ui);
                glib::ControlFlow::Continue
            }
        ),
    );
    ui.window.present();
}

fn send(ui: &Rc<Ui>, req: Request) {
    match call(&req) {
        Ok(r) if r.ok => {
            if let Some(s) = r.status {
                apply_status(ui, Some(&s));
            }
        }
        Ok(r) => toast(ui, &r.error.unwrap_or_else(|| "daemon error".into())),
        Err(_) => apply_status(ui, None),
    }
}

fn refresh(ui: &Rc<Ui>) {
    let status = call(&Request::Status).ok().and_then(|r| r.status);
    apply_status(ui, status.as_ref());
}

fn apply_status(ui: &Rc<Ui>, status: Option<&Status>) {
    ui.updating.set(true);
    match status {
        None => {
            ui.banner.set_title("The hyperscreen daemon is not running");
            ui.banner.set_button_label(Some("Start"));
            ui.banner.set_revealed(true);
            ui.enabled.set_sensitive(false);
            ui.follow_row.set_visible(false);
        }
        Some(s) => {
            ui.enabled.set_sensitive(true);
            ui.banner.set_revealed(s.blocked);
            if s.blocked {
                ui.banner.set_title(
                    "Another program (hyprsunset?) controls the screen colour. Stop it first.",
                );
                ui.banner.set_button_label(None);
            }
            ui.enabled.set_active(s.mode != "off");
            ui.enabled.set_subtitle(&match (s.mode.as_str(), &s.slot) {
                ("off", _) => "Off".to_string(),
                ("manual", _) => "Manual".to_string(),
                (_, Some(slot)) => format!("Following schedule · slot {slot}"),
                _ => "Following schedule · outside any slot".to_string(),
            });
            if (ui.brightness.value() - s.brightness as f64).abs() >= 1.0 {
                ui.brightness.set_value(s.brightness as f64);
            }
            if (ui.temperature.value() - s.temperature as f64).abs() >= 1.0 {
                ui.temperature.set_value(s.temperature as f64);
            }
            ui.follow_row.set_visible(s.mode == "manual");
        }
    }
    ui.updating.set(false);
}

fn toast(ui: &Rc<Ui>, msg: &str) {
    let d = adw::AlertDialog::new(Some("Hyperscreen"), Some(msg));
    d.add_response("ok", "OK");
    d.present(Some(&ui.window));
}

fn rebuild_slots(ui: &Rc<Ui>) {
    for w in ui.slot_rows.borrow_mut().drain(..) {
        ui.slots_group.remove(&w);
    }
    let cfg = Config::load(&hyperscreen::config::config_path()).unwrap_or_default();
    let mut rows = ui.slot_rows.borrow_mut();
    if cfg.slots.is_empty() {
        let row = adw::ActionRow::builder()
            .title("No time slots")
            .subtitle("Add one with the + button")
            .build();
        ui.slots_group.add(&row);
        rows.push(row.upcast());
    }
    for (i, slot) in cfg.slots.iter().enumerate() {
        let row = adw::ActionRow::builder()
            .title(slot.label())
            .subtitle(format!("{}K · {}%", slot.temperature, slot.brightness))
            .build();
        row.add_prefix(&gtk::Image::from_icon_name("alarm-symbolic"));
        row.set_activatable(true);
        row.set_tooltip_text(Some("Click to edit"));
        row.connect_activated(glib::clone!(
            #[strong]
            ui,
            #[strong]
            slot,
            move |_| slot_dialog(&ui, Some((i, slot.clone())))
        ));
        let del = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Remove")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        del.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| edit_config(&ui, |c| {
                if i < c.slots.len() {
                    c.slots.remove(i);
                }
            })
        ));
        row.add_suffix(&del);
        ui.slots_group.add(&row);
        rows.push(row.upcast());
    }
}

/// Load → mutate → save → tell the daemon → redraw.
fn edit_config(ui: &Rc<Ui>, f: impl FnOnce(&mut Config)) {
    let path = hyperscreen::config::config_path();
    let result = Config::load(&path).and_then(|mut cfg| {
        f(&mut cfg);
        cfg.save(&path)
    });
    if let Err(e) = result {
        toast(ui, &format!("{e:#}"));
    }
    let _ = call(&Request::Reload);
    rebuild_slots(ui);
    refresh(ui);
}

/// Dialog to add a slot (`existing` = None) or edit slot `existing.0`.
fn slot_dialog(ui: &Rc<Ui>, existing: Option<(usize, Slot)>) {
    let (editing, init) = match &existing {
        Some((i, s)) => (Some(*i), s.clone()),
        None => (
            None,
            Slot {
                start: TimeOfDay(20 * 60),
                end: TimeOfDay(7 * 60),
                temperature: 4500,
                brightness: 90,
            },
        ),
    };
    let start = adw::EntryRow::builder()
        .title("Start (HH:MM)")
        .text("20:00")
        .build();
    let end = adw::EntryRow::builder()
        .title("End (HH:MM)")
        .text("07:00")
        .build();
    let temp = adw::SpinRow::with_range(MIN_TEMP as f64, MAX_TEMP as f64, 50.0);
    temp.set_title("Temperature (K)");
    temp.set_value(init.temperature as f64);
    let bright = adw::SpinRow::with_range(MIN_BRIGHTNESS as f64, MAX_BRIGHTNESS as f64, 1.0);
    bright.set_title("Brightness (%)");
    bright.set_value(init.brightness as f64);
    let error = gtk::Label::builder()
        .css_classes(["error"])
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    let add = gtk::Button::builder()
        .label("Add")
        .css_classes(["suggested-action", "pill"])
        .halign(gtk::Align::Center)
        .build();

    let group = adw::PreferencesGroup::new();
    for w in [
        start.upcast_ref::<gtk::Widget>(),
        end.upcast_ref(),
        temp.upcast_ref(),
        bright.upcast_ref(),
    ] {
        group.add(w);
    }
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    body.append(&group);
    body.append(&error);
    body.append(&add);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&body));
    let dialog = adw::Dialog::builder()
        .title(if editing.is_some() {
            "Edit time slot"
        } else {
            "New time slot"
        })
        .content_width(380)
        .child(&toolbar)
        .build();

    add.connect_clicked(glib::clone!(
        #[strong]
        ui,
        #[weak]
        dialog,
        move |_| {
            let slot = TimeOfDay::parse(&start.text()).and_then(|s| {
                let e = TimeOfDay::parse(&end.text())?;
                let slot = Slot {
                    start: s,
                    end: e,
                    temperature: temp.value() as u32,
                    brightness: bright.value() as u8,
                };
                slot.validate()?;
                Ok(slot)
            });
            match slot {
                Ok(slot) => {
                    dialog.close();
                    edit_config(&ui, |c| match editing {
                        Some(i) if i < c.slots.len() => {
                            let patch = SlotPatch {
                                start: Some(slot.start),
                                end: Some(slot.end),
                                temperature: Some(slot.temperature),
                                brightness: Some(slot.brightness),
                            };
                            if let Err(e) = c.edit_slot(i, patch) {
                                eprintln!("hyperscreen: {e:#}");
                            }
                        }
                        Some(_) => {}
                        None => c.slots.push(slot),
                    });
                }
                Err(e) => {
                    error.set_text(&format!("{e:#}"));
                    error.set_visible(true);
                }
            }
        }
    ));
    dialog.present(Some(&ui.window));
}
