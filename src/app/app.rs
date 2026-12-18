use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::sleep;

use super::config::*;
use crate::handler::*;
use crate::input::*;
use crate::instance::*;
use crate::launch::*;
use crate::monitor::Monitor;
use crate::profiles::*;
use crate::util::*;

use eframe::egui::{self, Key};

#[derive(Eq, PartialEq)]
pub enum MenuPage {
    Home,
    Settings,
    Profiles,
    EditHandler,
    Game,
    Instances,
}

#[derive(Eq, PartialEq)]
pub enum SettingsPage {
    General,
    Gamescope,
    Handler,
}

pub struct PartyApp {
    pub installed_steamapps: Vec<Option<steamlocate::App>>,
    pub needs_update: Arc<AtomicBool>,
    pub running_in_plasma: bool,
    pub options: PartyConfig,
    pub cur_page: MenuPage,
    pub settings_page: SettingsPage,
    pub infotext: String,

    pub monitors: Vec<Monitor>,
    pub input_devices: Vec<InputDevice>,
    pub instances: Vec<Instance>,
    pub instance_add_dev: Option<usize>,
    pub profiles: Vec<String>,

    pub handlers: Vec<Handler>,
    pub selected_handler: usize,
    pub handler_edit: Option<Handler>,
    /// Single handler which gets exclusive focus, replacing menus
    pub handler_exclusive: Option<Handler>,

    pub loading_msg: Option<String>, // Base message + elapsed time appended if needed
    pub loading_base_msg: Option<String>, // The message a task started with
    pub loading_since: Option<std::time::Instant>,
    pub running: Vec<RunningGame>,
    pub task: Option<std::thread::JoinHandle<Vec<RunningGame>>>,
}

macro_rules! cur_handler {
    ($self:expr) => {
        &$self.handlers[$self.selected_handler]
    };
}

impl PartyApp {
    pub fn new(monitors: Vec<Monitor>, handler_exclusive: Option<Handler>) -> Self {
        let options = load_cfg();
        let input_devices = scan_input_devices(&options.pad_filter_type);
        let handlers = match handler_exclusive {
            Some(_) => Vec::new(),
            None => scan_handlers(),
        };
        let cur_page = match handler_exclusive {
            Some(_) => MenuPage::Instances,
            None => MenuPage::Home,
        };

        let mut app = Self {
            installed_steamapps: get_installed_steamapps(),
            needs_update: Arc::new(AtomicBool::new(false)),
            running_in_plasma: std::env::var("XDG_CURRENT_DESKTOP")
                .map(|d| d == "KDE")
                .unwrap_or(false),
            options,
            cur_page,
            settings_page: SettingsPage::General,
            infotext: String::new(),
            monitors,
            input_devices,
            instances: Vec::new(),
            instance_add_dev: None,
            handlers,
            selected_handler: 0,
            handler_edit: None,
            handler_exclusive,
            profiles: scan_profiles(),
            loading_msg: None,
            loading_base_msg: None,
            loading_since: None,
            running: Vec::new(),
            task: None,
        };

        // SteamOS gaming mode nested kwin will have XDG_CURRENT_DESKTOP=gamescope
        // but HOMETEST_DESKTOP_SESSION=plasma
        if std::env::var("HOMETEST_DESKTOP_SESSION")
            .map(|d| d == "plasma")
            .unwrap_or(false) {
            app.running_in_plasma = true;
        }

        if !app.running_in_plasma {
            app.options.enable_kwin_script = false;
        }

        if app.options.check_for_updates {
            let needs_update = app.needs_update.clone();
            app.spawn_task("Checking for updates", move || {
                needs_update.store(check_for_partydeck_update(), Ordering::Relaxed);
                Vec::new()
            });
        }

        app
    }
}

impl eframe::App for PartyApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if !raw_input.focused || self.task.is_some() {
            return;
        }
        match self.cur_page {
            MenuPage::Instances => self.handle_devices_instance_menu(),
            _ => self.handle_gamepad_gui(raw_input),
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.running.retain(|game| !game.worker.is_finished());
        if !self.running.is_empty() || self.task.is_some() {
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                msg(
                    "PartyDeck",
                    "Close running games and wait for startup to finish before quitting.",
                );
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if !self.running.is_empty() {
            egui::TopBottomPanel::top("running_games").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong("Running");
                    for game in &self.running {
                        ui.separator();
                        ui.label(format!(
                            "{} · {} · Monitor {}",
                            game.name,
                            game.instance.profname,
                            game.instance.monitor + 1
                        ))
                        .on_hover_text(game.devices.join("\n"));
                    }
                });
            });
        }
        egui::TopBottomPanel::top("menu_nav_panel").show(ctx, |ui| {
            if self.task.is_some() {
                ui.disable();
            }
            self.display_panel_top(ui);
        });

        if !self.is_lite() {
            egui::SidePanel::left("games_panel")
                .resizable(false)
                .exact_width(200.0)
                .show(ctx, |ui| {
                    if self.task.is_some() {
                        ui.disable();
                    }
                    self.display_panel_left(ui);
                });
        }

        if self.cur_page == MenuPage::Instances {
            egui::SidePanel::right("devices_panel")
                .resizable(false)
                .exact_width(180.0)
                .show(ctx, |ui| {
                    if self.task.is_some() {
                        ui.disable();
                    }
                    self.display_panel_right(ui, ctx);
                });
        }

        if (self.cur_page != MenuPage::Home) && (self.cur_page != MenuPage::Instances) {
            self.display_panel_bottom(ctx);
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.task.is_some() {
                ui.disable();
            }
            let scroll = &ui.style().spacing.scroll;
            let corner = scroll.bar_width + scroll.bar_outer_margin;
            let mut tracks = ui.available_rect_before_wrap();
            // Shorten the floating scrollbars so their ends stay clear of each other.
            tracks.max = (tracks.max - egui::Vec2::splat(corner)).max(tracks.min);
            egui::ScrollArea::both()
                .id_salt(std::mem::discriminant(&self.cur_page))
                .auto_shrink([false, false])
                .scroll_bar_rect(tracks)
                .show(ui, |ui| match self.cur_page {
                    MenuPage::Home => self.display_page_main(ui),
                    MenuPage::Settings => self.display_page_settings(ui),
                    MenuPage::Profiles => self.display_page_profiles(ui),
                    MenuPage::EditHandler => self.display_page_edit_handler(ui),
                    MenuPage::Game => self.display_page_game(ui),
                    MenuPage::Instances => self.display_page_instances(ui),
                });
        });

        if let Some(handle) = self.task.take() {
            if handle.is_finished() {
                match handle.join() {
                    Ok(games) => self.running.extend(games),
                    Err(_) => msg("PartyDeck", "Background task failed."),
                }
                self.loading_since = None;
                self.loading_msg = None;
                self.loading_base_msg = None;
            } else {
                self.task = Some(handle);
            }
        }
        if let Some(start) = self.loading_since {
            // Display how long the task has been running for
            let secs = start.elapsed().as_secs();
            if secs > 20 {
                if let Some(base) = &self.loading_base_msg {
                    self.loading_msg = Some(format!("{base} ({secs}s)"));
                }
            }
        }
        if let Some(msg) = &self.loading_msg {
            egui::Area::new("loading".into())
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(egui::Color32::from_rgba_premultiplied(0, 0, 0, 192))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(16, 12))
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.add(egui::widgets::Spinner::new().size(40.0));
                                ui.add_space(8.0);
                                ui.label(msg);
                            });
                        });
                });
        }
        if ctx.input(|input| input.focused) {
            ctx.request_repaint_after(std::time::Duration::from_millis(33)); // 30 fps
        }
    }
}

impl PartyApp {
    pub fn spawn_task<F>(&mut self, msg: &str, f: F)
    where
        F: FnOnce() -> Vec<RunningGame> + Send + 'static,
    {
        self.loading_msg = Some(msg.to_string());
        self.loading_base_msg = Some(msg.to_string());
        self.loading_since = Some(std::time::Instant::now());
        self.task = Some(std::thread::spawn(f));
    }

    /// Is PartyDeck scoped to a single pre-defined handler?
    pub fn is_lite(&self) -> bool {
        self.handler_exclusive.is_some()
    }

    /// Steps an instance's profile through Guest and then each saved profile, wrapping around.
    fn cycle_profile(&mut self, inst: usize, forward: bool) {
        let choices: Vec<Option<String>> = std::iter::once(None)
            .chain(self.profiles.iter().cloned().map(Some))
            .collect();
        let n = choices.len();
        let profile = &mut self.instances[inst].profile;
        let pos = choices.iter().position(|c| c == profile).unwrap_or(0);
        let next = if forward { (pos + 1) % n } else { (pos + n - 1) % n };
        *profile = choices[next].clone();
    }

    fn handle_gamepad_gui(&mut self, raw_input: &mut egui::RawInput) {
        let mut key: Option<egui::Key> = None;
        let is_lite = self.is_lite();
        for pad in &mut self.input_devices {
            if !pad.enabled() || self.running.iter().any(|g| g.uses_device(pad)) {
                continue;
            }
            match pad.poll() {
                Some(PadButton::ABtn) => key = Some(Key::Enter),
                Some(PadButton::BBtn) => {
                    if is_lite {
                        self.cur_page = MenuPage::Instances;
                    } else {
                        self.cur_page = MenuPage::Home;
                    }
                }
                Some(PadButton::XBtn) => {
                    self.profiles = scan_profiles();
                    self.cur_page = MenuPage::Profiles;
                }
                Some(PadButton::YBtn) => self.cur_page = MenuPage::Settings,
                Some(PadButton::SelectBtn) => key = Some(Key::Tab),
                Some(PadButton::StartBtn) => {
                    if self.cur_page == MenuPage::Game {
                        self.instances.clear();
                        self.profiles = scan_profiles();
                        self.instance_add_dev = None;
                        self.cur_page = MenuPage::Instances;
                    }
                }
                Some(PadButton::Up) => key = Some(Key::ArrowUp),
                Some(PadButton::Down) => key = Some(Key::ArrowDown),
                Some(PadButton::Left) => key = Some(Key::ArrowLeft),
                Some(PadButton::Right) => key = Some(Key::ArrowRight),
                Some(_) => {}
                None => {}
            }
        }

        if let Some(key) = key {
            raw_input.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            });
        }
    }

    fn handle_devices_instance_menu(&mut self) {
        for i in 0..self.input_devices.len() {
            if !self.input_devices[i].enabled() || self.device_busy(&self.input_devices[i]) {
                continue;
            }
            match self.input_devices[i].poll() {
                Some(PadButton::ABtn) | Some(PadButton::ZKey) | Some(PadButton::RightClick) => {
                    if self.input_devices[i].device_type() != DeviceType::Gamepad
                        && !self.options.kbm_support
                    {
                        continue;
                    }
                    if !self.options.allow_multiple_instances_on_same_device
                        && self.is_device_in_any_instance(i)
                    {
                        continue;
                    }
                    // Prevent same keyboard/mouse device in multiple instances due to current custom gamescope limitations
                    // TODO: Remove this when custom gamescope supports the same keyboard/mouse device for multiple instances
                    if self.input_devices[i].device_type() != DeviceType::Gamepad
                        && self.is_device_in_any_instance(i)
                    {
                        continue;
                    }

                    match self.instance_add_dev {
                        Some(inst) => {
                            // Add the device in the instance only if it's not already there
                            if !self.is_device_in_instance(inst, i) {
                                self.instance_add_dev = None;
                                self.instances[inst].devices.push(i);
                            } else {
                                continue;
                            }
                        }
                        None => {
                            self.instances.push(Instance {
                                slot: 0,
                                devices: vec![i],
                                profname: String::new(),
                                profile: None,
                                monitor: 0,
                                width: 0,
                                height: 0,
                            });
                        }
                    }
                }
                Some(PadButton::BBtn) | Some(PadButton::XKey) => {
                    if self.instance_add_dev != None {
                        self.instance_add_dev = None;
                    } else if self.is_device_in_any_instance(i) {
                        self.remove_device(i);
                    } else if self.instances.len() < 1 {
                        self.cur_page = MenuPage::Game;
                    }
                }
                Some(PadButton::YBtn) | Some(PadButton::AKey) => {
                    if self.instance_add_dev == None {
                        if let Some((instance, _)) = self.find_device_in_instance(i) {
                            self.instance_add_dev = Some(instance);
                        }
                    }
                }
                Some(PadButton::StartBtn) => {
                    if self.instances.len() > 0 && self.is_device_in_any_instance(i) {
                        self.prepare_game_launch();
                        return;
                    }
                }
                // A controller already added as a player cycles its own player row's
                // profile with Left/Right and its monitor with Up/Down (no mouse/kbd).
                Some(PadButton::Right) => {
                    if let Some((inst, _)) = self.find_device_in_instance(i) {
                        self.cycle_profile(inst, true);
                    }
                }
                Some(PadButton::Left) => {
                    if let Some((inst, _)) = self.find_device_in_instance(i) {
                        self.cycle_profile(inst, false);
                    }
                }
                Some(PadButton::Down) => {
                    if self.options.gamescope_sdl_backend {
                        if let Some((inst, _)) = self.find_device_in_instance(i) {
                            let n = self.monitors.len();
                            if n > 0 {
                                let m = &mut self.instances[inst].monitor;
                                *m = (*m + 1) % n;
                            }
                        }
                    }
                }
                Some(PadButton::Up) => {
                    if self.options.gamescope_sdl_backend {
                        if let Some((inst, _)) = self.find_device_in_instance(i) {
                            let n = self.monitors.len();
                            if n > 0 {
                                let m = &mut self.instances[inst].monitor;
                                *m = (*m + n - 1) % n;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn is_device_in_any_instance(&self, dev: usize) -> bool {
        for instance in &self.instances {
            if instance.devices.contains(&dev) {
                return true;
            }
        }
        false
    }

    fn is_device_in_instance(&self, instance_index: usize, dev: usize) -> bool {
        if self.instances[instance_index].devices.contains(&dev) {
            return true;
        }
        false
    }

    fn find_device_in_instance(&mut self, dev: usize) -> Option<(usize, usize)> {
        for (i, instance) in self.instances.iter().enumerate() {
            for (d, device) in instance.devices.iter().enumerate() {
                if device == &dev {
                    return Some((i, d));
                }
            }
        }
        None
    }

    fn find_device_in_instance_from_end(&mut self, dev: usize) -> Option<(usize, usize)> {
        for (i, instance) in self.instances.iter().enumerate().rev() {
            for (d, device) in instance.devices.iter().enumerate() {
                if device == &dev {
                    return Some((i, d));
                }
            }
        }
        None
    }

    pub fn remove_device(&mut self, dev: usize) {
        if let Some((instance_index, device_index)) = self.find_device_in_instance_from_end(dev) {
            self.instances[instance_index].devices.remove(device_index);
            if self.instances[instance_index].devices.is_empty() {
                self.instances.remove(instance_index);
            }
        }
    }

    pub fn remove_device_instance(&mut self, instance_index: usize, dev: usize) {
        let device_index = self.instances[instance_index]
            .devices
            .iter()
            .position(|device| device == &dev);

        if let Some(d) = device_index {
            self.instances[instance_index].devices.remove(d);

            if self.instances[instance_index].devices.is_empty() {
                self.instances.remove(instance_index);
            }
        }
    }

    pub fn device_busy(&self, device: &InputDevice) -> bool {
        !(self.options.allow_multiple_instances_on_same_device
            && device.device_type() == DeviceType::Gamepad)
            && self.running.iter().any(|game| game.uses_device(device))
    }

    pub fn prepare_game_launch(&mut self) {
        if self.instances.is_empty() || self.task.is_some() {
            return;
        }
        if self
            .instances
            .iter()
            .flat_map(|i| &i.devices)
            .any(|&d| self.device_busy(&self.input_devices[d]))
        {
            msg("Launch Error", "An input device is already in use.");
            return;
        }
        let handler = if let Some(h) = self.handler_exclusive.clone() {
            h
        } else {
            cur_handler!(self).to_owned()
        };

        let _ = save_cfg(&self.options);

        // Apply config overrides from handler settings to active config
        let mut cfg = self.options.with_overrides(&handler.overrides);
        // KWin applies one layout to all Gamescope windows until the last one exits.
        let script = self.running.first().and_then(|game| game.script.clone());
        if !self.running.is_empty() {
            cfg.enable_kwin_script = script.is_some();
            if let Some(script) = &script {
                cfg.vertical_two_player = script.vertical;
            }
        }
        let mut layout: Vec<_> = self.running.iter().map(|g| g.instance.clone()).collect();
        if !cfg.gamescope_sdl_backend {
            for instance in &mut self.instances {
                instance.monitor = 0;
            }
        }
        if let Err(err) = reserve_instances(&mut self.instances, &layout, cfg.enable_kwin_script) {
            msg("Launch Error", &err);
            return;
        }
        let active = layout.len();
        layout.append(&mut self.instances);
        if cfg.gamescope_sdl_backend {
            set_instance_resolutions_multimonitor(&mut layout, &self.monitors, &cfg);
        } else {
            set_instance_resolutions(&mut layout, &self.monitors[0], &cfg);
        }
        let instances = layout.split_off(active);
        let dev_infos: Vec<DeviceInfo> = self.input_devices.iter().map(|p| p.info()).collect();
        self.instance_add_dev = None;
        self.cur_page = if self.is_lite() {
            MenuPage::Instances
        } else {
            MenuPage::Home
        };
        self.spawn_task(
            "Launching...\n\nDon't press any buttons or move any analog sticks or mice.",
            move || {
                sleep(std::time::Duration::from_secs_f32(1.5));
                launch_game(&handler, &dev_infos, instances, &cfg, script)
            },
        );
    }
}
