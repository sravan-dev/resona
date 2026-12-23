// No console window next to the app on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod apo;
mod dsp;
#[cfg_attr(windows, path = "engine_windows.rs")]
mod engine;
mod settings;
#[cfg_attr(windows, path = "viz_windows.rs")]
mod viz;

use adw::prelude::*;
use engine::{Engine, Sink};
use gtk::{cairo, gio, glib};
use settings::*;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::f64::consts::PI;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use viz::Visualizer;

const APP_ID: &str = "io.github.resona.Equalizer";
static START_HIDDEN: AtomicBool = AtomicBool::new(false);

const GREEN: (f64, f64, f64) = (0.239, 0.863, 0.333);
const FX_NAMES: [&str; 5] = ["Clarity", "Ambience", "Surround Sound", "Dynamic Boost", "Bass Boost"];
const FX_HINTS: [&str; 5] = [
    "Lifts the highs for crisper detail",
    "Adds a sense of room with a short delayed cross-feed",
    "Widens the stereo image",
    "Makes everything louder, using a limiter so nothing distorts",
    "Lifts the deep lows below 100 Hz",
];

const CSS: &str = r#"
window.resona, window.resona .main { background-color: #161817; }
window.resona headerbar { background-color: #161817; box-shadow: none; min-height: 36px; }
.app-title { color: #3ddc55; font-weight: 800; letter-spacing: 3px; font-size: 0.9em; }
.panel { background-color: #202322; border-radius: 14px; }
.picker > button { background-color: #0e100f; border-radius: 10px; padding: 9px 14px; box-shadow: none; }
.picker > button:hover { background-color: #121514; }
.fx-label { font-size: 0.85em; color: #c9cecb; }
scale.fx trough { min-height: 4px; border-radius: 4px; background-color: #3a3f3c; }
scale.fx highlight { background-color: #3ddc55; border-radius: 4px; }
scale.fx slider { min-width: 14px; min-height: 14px; margin: -6px; border-radius: 999px;
  background-color: #3ddc55; border: 2px solid #202322; box-shadow: 0 0 6px rgba(61,220,85,0.6); }
scale.fx:disabled slider { background-color: #555b57; box-shadow: none; }
.knob-label { font-size: 0.72em; color: #aeb4b0; }
button.power { min-width: 84px; min-height: 84px; padding: 0; border-radius: 999px;
  background-image: radial-gradient(circle at 50% 35%, #3d413f, #232624); color: #7d837f;
  box-shadow: 0 0 0 7px #1d201f, 0 4px 14px rgba(0,0,0,0.5); }
button.power:hover { color: #a9afab; }
button.power.on { background-image: radial-gradient(circle at 50% 35%, #8bff96, #1fbe3c); color: #0b2410;
  box-shadow: 0 0 0 7px #17351e, 0 0 32px rgba(61,220,85,0.55); }
button.round, .round > button { min-width: 42px; min-height: 42px; padding: 0; border-radius: 999px;
  background-color: #202322; color: #c9cecb; box-shadow: none; }
button.round:hover, .round > button:hover { background-color: #2a2e2c; }
.status { font-size: 0.8em; color: #8d938f; }
.status.on { color: #3ddc55; }
"#;

// The graph's x axis spans half an octave either side of the outer bands, so
// the default bands sit exactly above the evenly spaced knobs.
const X_LO: f64 = 22.097;
const X_HI: f64 = 22_627.4;
const GRAPH_L: f64 = 30.0;
const GRAPH_R: f64 = 12.0;

struct State {
    settings: Settings,
    engine: Engine,
    viz: Visualizer,
    sinks: Vec<Sink>,
    active_target: Option<String>,
    generation: u64,
    hidden_notice_sent: bool,
    history: VecDeque<f32>,
    last_level: Instant,
    hover_band: Option<usize>,
    drag_band: Option<usize>,
    drag_start: f64,
    knob_drag: Option<(usize, f64)>,
}

struct Ui {
    window: adw::ApplicationWindow,
    power: gtk::Button,
    status: gtk::Label,
    output: gtk::DropDown,
    preset: gtk::DropDown,
    preset_names: RefCell<Vec<String>>,
    visualizer: gtk::DrawingArea,
    graph: gtk::DrawingArea,
    knobs: Vec<gtk::DrawingArea>,
    knob_labels: Vec<gtk::Label>,
    fx: Vec<gtk::Scale>,
    compact_button: gtk::Button,
    expanded: Vec<gtk::Widget>,
    toasts: adw::ToastOverlay,
    syncing: Cell<bool>,
    flush_pending: Cell<bool>,
}

struct AppCtx {
    state: RefCell<State>,
    ui: Ui,
}
type Ctx = Rc<AppCtx>;

fn main() -> glib::ExitCode {
    let mut args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--print-config") {
        print!("{}", engine::build_config(&Settings::load(), "TARGET"));
        return glib::ExitCode::SUCCESS;
    }
    if let Some(i) = args.iter().position(|a| a == "--background") {
        args.remove(i);
        START_HIDDEN.store(true, Ordering::SeqCst);
    }
    let mut flags = gio::ApplicationFlags::empty();
    // Windows has no session bus to find a running instance through.
    if cfg!(windows) || std::env::var_os("RESONA_SNAPSHOT").is_some() {
        flags |= gio::ApplicationFlags::NON_UNIQUE;
    }
    let app = adw::Application::builder().application_id(APP_ID).flags(flags).build();
    app.connect_startup(|_| {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        let css = gtk::CssProvider::new();
        css.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(
            &gtk::gdk::Display::default().expect("no display"),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    });
    app.connect_activate(|app| {
        if let Some(w) = app.windows().first() {
            w.present();
            return;
        }
        build(app);
    });
    app.run_with_args(&args)
}

// ---------------------------------------------------------------- geometry

struct Geom {
    l: f64,
    t: f64,
    w: f64,
    h: f64,
}

impl Geom {
    fn new(w: f64, h: f64) -> Self {
        Geom { l: GRAPH_L, t: 16.0, w: w - GRAPH_L - GRAPH_R, h: h - 16.0 - 10.0 }
    }
    fn x(&self, f: f64) -> f64 {
        self.l + (f / X_LO).ln() / (X_HI / X_LO).ln() * self.w
    }
    fn f(&self, x: f64) -> f64 {
        X_LO * (X_HI / X_LO).powf((x - self.l) / self.w)
    }
    fn y(&self, db: f64) -> f64 {
        self.t + (GAIN_RANGE - db.clamp(-GAIN_RANGE, GAIN_RANGE)) / (2.0 * GAIN_RANGE) * self.h
    }
    fn db_per_px(&self) -> f64 {
        2.0 * GAIN_RANGE / self.h
    }
}

fn graph_geom(area: &gtk::DrawingArea) -> Geom {
    Geom::new(area.width() as f64, area.height() as f64)
}

fn nearest_band(s: &Settings, g: &Geom, x: f64) -> usize {
    (0..10)
        .min_by(|&a, &b| {
            let da = (g.x(s.freqs[a]) - x).abs();
            let db = (g.x(s.freqs[b]) - x).abs();
            da.total_cmp(&db)
        })
        .unwrap_or(0)
}

fn knob_pos(s: &Settings, i: usize) -> f64 {
    let (lo, hi) = freq_range(i);
    ((s.freqs[i] / lo).ln() / (hi / lo).ln()).clamp(0.0, 1.0)
}

fn knob_freq(i: usize, pos: f64) -> f64 {
    let (lo, hi) = freq_range(i);
    let f = lo * (hi / lo).powf(pos.clamp(0.0, 1.0));
    if f < 1000.0 { f.round() } else { (f / 10.0).round() * 10.0 }
}

fn fx_value(fx: &Effects, i: usize) -> f64 {
    [fx.clarity, fx.ambience, fx.surround, fx.dynamic, fx.bass][i]
}

fn set_fx_value(fx: &mut Effects, i: usize, v: f64) {
    *[&mut fx.clarity, &mut fx.ambience, &mut fx.surround, &mut fx.dynamic, &mut fx.bass][i] = v;
}

// ---------------------------------------------------------------- build

fn build(app: &adw::Application) {
    let settings = Settings::load();
    let snapshot = std::env::var_os("RESONA_SNAPSHOT");

    let title = gtk::Label::new(Some("RESONA"));
    title.add_css_class("app-title");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));

    // Preset + output pickers.
    let preset = gtk::DropDown::from_strings(&[]);
    preset.add_css_class("picker");
    preset.set_tooltip_text(Some("Preset"));
    let output = gtk::DropDown::from_strings(&[]);
    output.add_css_class("picker");
    output.set_tooltip_text(Some("Output device"));
    let pickers = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    pickers.set_homogeneous(true);
    pickers.append(&preset);
    pickers.append(&output);

    // Visualizer.
    let visualizer = gtk::DrawingArea::new();
    visualizer.set_content_height(104);
    visualizer.set_margin_start(14);
    visualizer.set_margin_end(14);
    visualizer.set_margin_top(10);
    visualizer.set_margin_bottom(10);
    let viz_panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    viz_panel.add_css_class("panel");
    viz_panel.append(&visualizer);

    // Effects.
    let fx_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    fx_box.set_valign(gtk::Align::Center);
    fx_box.set_margin_start(16);
    fx_box.set_margin_end(16);
    fx_box.set_margin_top(14);
    fx_box.set_margin_bottom(14);
    let limiter = engine::has_limiter();
    let mut fx = Vec::new();
    for (i, name) in FX_NAMES.iter().enumerate() {
        let label = gtk::Label::builder().label(*name).xalign(0.0).build();
        label.add_css_class("fx-label");
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.01);
        scale.set_draw_value(false);
        scale.add_css_class("fx");
        scale.set_tooltip_text(Some(FX_HINTS[i]));
        if i == 3 && !limiter {
            scale.set_sensitive(false);
            scale.set_tooltip_text(Some(if cfg!(windows) {
                "Not available on Windows yet"
            } else {
                "Needs the limiter: sudo apt install swh-plugins"
            }));
        }
        if i > 0 {
            label.set_margin_top(8);
        }
        fx_box.append(&label);
        fx_box.append(&scale);
        fx.push(scale);
    }
    let fx_panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    fx_panel.add_css_class("panel");
    fx_panel.set_width_request(220);
    fx_panel.append(&fx_box);

    // EQ graph + knobs.
    let graph = gtk::DrawingArea::new();
    graph.set_content_height(220);
    graph.set_hexpand(true);
    graph.set_vexpand(true);
    let knob_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    knob_row.set_homogeneous(true);
    knob_row.set_margin_start(GRAPH_L as i32);
    knob_row.set_margin_end(GRAPH_R as i32);
    let mut knobs = Vec::new();
    let mut knob_labels = Vec::new();
    for i in 0..10 {
        let label = gtk::Label::new(Some(&format_freq(BANDS[i])));
        label.add_css_class("knob-label");
        let knob = gtk::DrawingArea::new();
        knob.set_content_width(38);
        knob.set_content_height(38);
        knob.set_halign(gtk::Align::Center);
        knob.set_tooltip_text(Some("Drag or scroll to move this band. Double-click to reset."));
        let col = gtk::Box::new(gtk::Orientation::Vertical, 3);
        col.append(&label);
        col.append(&knob);
        knob_row.append(&col);
        knobs.push(knob);
        knob_labels.push(label);
    }
    let eq_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    eq_box.set_margin_start(10);
    eq_box.set_margin_end(10);
    eq_box.set_margin_top(6);
    eq_box.set_margin_bottom(12);
    eq_box.append(&graph);
    eq_box.append(&knob_row);
    let eq_panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    eq_panel.add_css_class("panel");
    eq_panel.set_hexpand(true);
    eq_panel.append(&eq_box);

    let main_row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    main_row.set_vexpand(true);
    main_row.append(&fx_panel);
    main_row.append(&eq_panel);

    // Bottom bar: menu, power, compact toggle.
    let menu = gio::Menu::new();
    let presets_section = gio::Menu::new();
    presets_section.append(Some("Save Preset…"), Some("app.save-preset"));
    presets_section.append(Some("Delete Preset"), Some("app.delete-preset"));
    presets_section.append(Some("Reset All"), Some("app.reset"));
    menu.append_section(None, &presets_section);
    let options = gio::Menu::new();
    options.append(Some("Prevent Clipping"), Some("app.prevent-clipping"));
    // On Windows, Equalizer APO keeps the settings active without Resona.
    if !cfg!(windows) {
        options.append(Some("Start on Login"), Some("app.autostart"));
    }
    menu.append_section(None, &options);
    let app_section = gio::Menu::new();
    app_section.append(Some("About Resona"), Some("app.about"));
    app_section.append(Some("Quit"), Some("app.quit"));
    menu.append_section(None, &app_section);
    let menu_button = gtk::MenuButton::builder()
        .icon_name("format-justify-fill-symbolic")
        .menu_model(&menu)
        .direction(gtk::ArrowType::Up)
        .valign(gtk::Align::Center)
        .build();
    menu_button.add_css_class("round");

    let power_icon = gtk::Image::from_icon_name("system-shutdown-symbolic");
    power_icon.set_pixel_size(34);
    let power = gtk::Button::builder().child(&power_icon).halign(gtk::Align::Center).build();
    power.add_css_class("power");
    power.set_tooltip_text(Some("Turn the equalizer on or off"));
    let status = gtk::Label::new(Some("Off"));
    status.add_css_class("status");
    let power_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
    power_box.set_margin_top(8);
    power_box.append(&power);
    power_box.append(&status);

    let compact_button = gtk::Button::from_icon_name("view-restore-symbolic");
    compact_button.add_css_class("round");
    compact_button.set_valign(gtk::Align::Center);
    compact_button.set_tooltip_text(Some("Compact view"));

    let bottom = gtk::CenterBox::new();
    bottom.set_start_widget(Some(&menu_button));
    bottom.set_center_widget(Some(&power_box));
    bottom.set_end_widget(Some(&compact_button));

    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
    content.add_css_class("main");
    content.set_margin_start(16);
    content.set_margin_end(16);
    content.set_margin_top(6);
    content.set_margin_bottom(14);
    content.append(&pickers);
    content.append(&viz_panel);
    content.append(&main_row);
    content.append(&bottom);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&content));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Resona")
        .default_width(940)
        .default_height(720)
        .content(&view)
        .build();
    window.add_css_class("resona");

    let ctx: Ctx = Rc::new(AppCtx {
        state: RefCell::new(State {
            settings,
            engine: Engine::new(),
            viz: Visualizer::new(),
            sinks: Vec::new(),
            active_target: None,
            generation: 0,
            hidden_notice_sent: false,
            history: VecDeque::new(),
            last_level: Instant::now(),
            hover_band: None,
            drag_band: None,
            drag_start: 0.0,
            knob_drag: None,
        }),
        ui: Ui {
            window,
            power,
            status,
            output,
            preset,
            preset_names: RefCell::new(Vec::new()),
            visualizer,
            graph,
            knobs,
            knob_labels,
            fx,
            compact_button,
            expanded: vec![viz_panel.upcast(), main_row.upcast()],
            toasts,
            syncing: Cell::new(false),
            flush_pending: Cell::new(false),
        },
    });

    connect_signals(&ctx, app);
    connect_graph(&ctx);
    connect_knobs(&ctx);
    install_actions(&ctx, app);
    refresh_outputs(&ctx, engine::list_sinks());
    sync_ui(&ctx);
    watch_devices(&ctx);
    start_ticks(&ctx);

    if let Some(path) = snapshot {
        // Debug aid: render the window to a PNG and quit, without touching audio routing.
        ctx.ui.window.present();
        let (c, app) = (ctx.clone(), app.clone());
        let started = Instant::now();
        glib::timeout_add_local(Duration::from_millis(2500), move || {
            // Slow machines may not have drawn the window yet, so try again.
            match save_snapshot(&c.ui.window, std::path::Path::new(&path)) {
                Err(e) if started.elapsed() < Duration::from_secs(20) => {
                    eprintln!("Snapshot not ready: {e}");
                    return glib::ControlFlow::Continue;
                }
                Err(e) => eprintln!("Snapshot failed: {e}"),
                Ok(()) => {}
            }
            app.quit();
            glib::ControlFlow::Break
        });
        return;
    }

    let enabled = ctx.state.borrow().settings.enabled;
    let hidden = START_HIDDEN.load(Ordering::SeqCst);
    if hidden && !enabled {
        app.quit();
        return;
    }
    if enabled {
        enable(&ctx);
    }
    if !hidden {
        ctx.ui.window.present();
    }
}

fn save_snapshot(win: &adw::ApplicationWindow, path: &std::path::Path) -> Result<(), String> {
    let paintable = gtk::WidgetPaintable::new(Some(win));
    let snap = gtk::Snapshot::new();
    paintable.snapshot(&snap, win.width() as f64, win.height() as f64);
    let node = snap.to_node().ok_or("the window is still empty")?;
    let renderer = win.renderer().ok_or("the window has no renderer")?;
    renderer.render_texture(node, None).save_to_png(path).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- signals

fn connect_signals(ctx: &Ctx, app: &adw::Application) {
    let ui = &ctx.ui;

    let c = ctx.clone();
    ui.power.connect_clicked(move |_| {
        if c.state.borrow().settings.enabled {
            disable(&c);
        } else {
            enable(&c);
        }
    });

    for (i, scale) in ui.fx.iter().enumerate() {
        let c = ctx.clone();
        scale.connect_value_changed(move |s| {
            if !c.ui.syncing.get() {
                set_fx_value(&mut c.state.borrow_mut().settings.fx, i, s.value());
                changed(&c);
            }
        });
    }

    let c = ctx.clone();
    ui.preset.connect_selected_notify(move |dd| {
        if c.ui.syncing.get() {
            return;
        }
        let Some(name) = c.ui.preset_names.borrow().get(dd.selected() as usize).cloned() else {
            return;
        };
        if name == CUSTOM {
            return;
        }
        {
            let mut st = c.state.borrow_mut();
            let Some(gains) = st.settings.preset_gains(&name) else { return };
            st.settings.gains = gains;
            st.settings.preset = name;
        }
        changed(&c);
    });

    let c = ctx.clone();
    ui.output.connect_selected_notify(move |dd| {
        if c.ui.syncing.get() {
            return;
        }
        let restart = {
            let mut st = c.state.borrow_mut();
            let Some(sink) = st.sinks.get(dd.selected() as usize).cloned() else { return };
            st.settings.output = Some(sink.name.clone());
            let _ = st.settings.save();
            st.settings.enabled && st.active_target.as_deref() != Some(&sink.name)
        };
        if restart {
            enable(&c);
        } else {
            start_viz(&c);
            update_power(&c);
        }
    });

    let c = ctx.clone();
    ui.compact_button.connect_clicked(move |_| {
        {
            let mut st = c.state.borrow_mut();
            st.settings.compact = !st.settings.compact;
            let _ = st.settings.save();
        }
        apply_compact(&c);
    });

    let c = ctx.clone();
    ui.visualizer.set_draw_func(move |_, cr, w, h| draw_visualizer(&c, cr, w as f64, h as f64));

    // The visualizer only records while the window is on screen.
    let c = ctx.clone();
    ui.window.connect_visible_notify(move |w| {
        if w.is_visible() {
            start_viz(&c);
        } else {
            c.state.borrow_mut().viz.stop();
        }
    });

    // Closing the window keeps the equalizer running in the background. On
    // Windows it stays on without Resona, so the app can simply exit.
    let c = ctx.clone();
    ui.window.connect_close_request(move |w| {
        let mut st = c.state.borrow_mut();
        if cfg!(windows) || !st.settings.enabled {
            return glib::Propagation::Proceed;
        }
        w.set_visible(false);
        if !st.hidden_notice_sent {
            st.hidden_notice_sent = true;
            let n = gio::Notification::new("Resona is still running");
            n.set_body(Some("The equalizer stays on. Open Resona again to change settings, or use Quit to stop it."));
            if let Some(app) = w.application() {
                app.send_notification(Some("running"), &n);
            }
        }
        glib::Propagation::Stop
    });

    let c = ctx.clone();
    app.connect_shutdown(move |_| {
        let mut st = c.state.borrow_mut();
        st.viz.stop();
        if !cfg!(windows) && st.engine.is_running() {
            let _ = st.settings.save();
            st.engine.stop();
            if let Some(t) = st.active_target.take() {
                engine::set_default_sink(&t);
            }
        }
    });
}

fn connect_graph(ctx: &Ctx) {
    let area = &ctx.ui.graph;

    let c = ctx.clone();
    area.set_draw_func(move |_, cr, w, h| draw_graph(&c, cr, w as f64, h as f64));

    let drag = gtk::GestureDrag::new();
    let c = ctx.clone();
    drag.connect_drag_begin(move |_, x, _| {
        let g = graph_geom(&c.ui.graph);
        let mut st = c.state.borrow_mut();
        let i = nearest_band(&st.settings, &g, x);
        st.drag_band = Some(i);
        st.drag_start = st.settings.gains[i];
        drop(st);
        c.ui.graph.queue_draw();
    });
    let c = ctx.clone();
    drag.connect_drag_update(move |_, _, dy| {
        let g = graph_geom(&c.ui.graph);
        {
            let mut st = c.state.borrow_mut();
            let Some(i) = st.drag_band else { return };
            let db = (st.drag_start - dy * g.db_per_px()).clamp(-GAIN_RANGE, GAIN_RANGE);
            st.settings.gains[i] = (db * 10.0).round() / 10.0;
            st.settings.preset = CUSTOM.into();
        }
        select_preset(&c, CUSTOM);
        changed(&c);
    });
    let c = ctx.clone();
    drag.connect_drag_end(move |_, _, _| {
        c.state.borrow_mut().drag_band = None;
        c.ui.graph.queue_draw();
    });
    area.add_controller(drag);

    let click = gtk::GestureClick::new();
    let c = ctx.clone();
    click.connect_pressed(move |_, n, x, _| {
        if n != 2 {
            return;
        }
        let g = graph_geom(&c.ui.graph);
        {
            let mut st = c.state.borrow_mut();
            let i = nearest_band(&st.settings, &g, x);
            st.settings.gains[i] = 0.0;
            st.settings.preset = CUSTOM.into();
        }
        select_preset(&c, CUSTOM);
        changed(&c);
    });
    area.add_controller(click);

    let motion = gtk::EventControllerMotion::new();
    let c = ctx.clone();
    motion.connect_motion(move |_, x, y| {
        let g = graph_geom(&c.ui.graph);
        let mut st = c.state.borrow_mut();
        let i = nearest_band(&st.settings, &g, x);
        let near = (g.x(st.settings.freqs[i]) - x).abs() < 26.0
            && (g.y(st.settings.gains[i]) - y).abs() < 26.0;
        let hover = near.then_some(i);
        if hover != st.hover_band {
            st.hover_band = hover;
            drop(st);
            c.ui.graph.queue_draw();
        }
    });
    let c = ctx.clone();
    motion.connect_leave(move |_| {
        c.state.borrow_mut().hover_band = None;
        c.ui.graph.queue_draw();
    });
    area.add_controller(motion);

    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let c = ctx.clone();
    scroll.connect_scroll(move |_, _, dy| {
        {
            let mut st = c.state.borrow_mut();
            let Some(i) = st.hover_band else { return glib::Propagation::Proceed };
            let db = (st.settings.gains[i] - dy * 0.5).clamp(-GAIN_RANGE, GAIN_RANGE);
            st.settings.gains[i] = (db * 2.0).round() / 2.0;
            st.settings.preset = CUSTOM.into();
        }
        select_preset(&c, CUSTOM);
        changed(&c);
        glib::Propagation::Stop
    });
    area.add_controller(scroll);
}

fn connect_knobs(ctx: &Ctx) {
    for (i, knob) in ctx.ui.knobs.iter().enumerate() {
        let c = ctx.clone();
        knob.set_draw_func(move |_, cr, w, h| draw_knob(&c, i, cr, w as f64, h as f64));

        let drag = gtk::GestureDrag::new();
        let c = ctx.clone();
        drag.connect_drag_begin(move |_, _, _| {
            let mut st = c.state.borrow_mut();
            let pos = knob_pos(&st.settings, i);
            st.knob_drag = Some((i, pos));
        });
        let c = ctx.clone();
        drag.connect_drag_update(move |_, dx, dy| {
            {
                let mut st = c.state.borrow_mut();
                let Some((_, start)) = st.knob_drag else { return };
                st.settings.freqs[i] = knob_freq(i, start + (dx - dy) / 160.0);
            }
            changed(&c);
        });
        let c = ctx.clone();
        drag.connect_drag_end(move |_, _, _| c.state.borrow_mut().knob_drag = None);
        knob.add_controller(drag);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let c = ctx.clone();
        scroll.connect_scroll(move |_, _, dy| {
            {
                let mut st = c.state.borrow_mut();
                let pos = knob_pos(&st.settings, i);
                st.settings.freqs[i] = knob_freq(i, pos - dy * 0.03);
            }
            changed(&c);
            glib::Propagation::Stop
        });
        knob.add_controller(scroll);

        let click = gtk::GestureClick::new();
        let c = ctx.clone();
        click.connect_pressed(move |_, n, _, _| {
            if n == 2 {
                c.state.borrow_mut().settings.freqs[i] = BANDS[i];
                changed(&c);
            }
        });
        knob.add_controller(click);
    }
}

fn install_actions(ctx: &Ctx, app: &adw::Application) {
    let save = gio::SimpleAction::new("save-preset", None);
    let c = ctx.clone();
    save.connect_activate(move |_, _| save_preset_dialog(&c));
    app.add_action(&save);

    let delete = gio::SimpleAction::new("delete-preset", None);
    let c = ctx.clone();
    delete.connect_activate(move |_, _| {
        let removed = {
            let mut st = c.state.borrow_mut();
            let name = st.settings.preset.clone();
            if st.settings.user_presets.remove(&name).is_some() {
                st.settings.preset = CUSTOM.into();
                let _ = st.settings.save();
                Some(name)
            } else {
                None
            }
        };
        match removed {
            Some(name) => {
                rebuild_presets(&c);
                toast(&c, &format!("Deleted preset “{name}”"));
            }
            None => toast(&c, "Only presets you saved yourself can be deleted"),
        }
    });
    app.add_action(&delete);

    let reset = gio::SimpleAction::new("reset", None);
    let c = ctx.clone();
    reset.connect_activate(move |_, _| {
        {
            let mut st = c.state.borrow_mut();
            let s = &mut st.settings;
            s.gains = [0.0; 10];
            s.freqs = BANDS;
            s.fx = Effects::default();
            s.preset = "Flat".into();
        }
        sync_ui(&c);
        changed(&c);
    });
    app.add_action(&reset);

    let clip = gio::SimpleAction::new_stateful(
        "prevent-clipping",
        None,
        &ctx.state.borrow().settings.prevent_clipping.to_variant(),
    );
    let c = ctx.clone();
    clip.connect_activate(move |a, _| {
        let on = !a.state().and_then(|v| v.get::<bool>()).unwrap_or(true);
        a.set_state(&on.to_variant());
        c.state.borrow_mut().settings.prevent_clipping = on;
        changed(&c);
    });
    app.add_action(&clip);

    let autostart =
        gio::SimpleAction::new_stateful("autostart", None, &autostart_enabled().to_variant());
    let c = ctx.clone();
    autostart.connect_activate(move |a, _| {
        let on = !a.state().and_then(|v| v.get::<bool>()).unwrap_or(false);
        match set_autostart(on) {
            Ok(()) => a.set_state(&on.to_variant()),
            Err(e) => toast(&c, &format!("Could not change login startup: {e}")),
        }
    });
    app.add_action(&autostart);

    let about = gio::SimpleAction::new("about", None);
    let c = ctx.clone();
    about.connect_activate(move |_, _| {
        adw::AboutDialog::builder()
            .application_name("Resona")
            .application_icon("multimedia-equalizer")
            .version(env!("CARGO_PKG_VERSION"))
            .comments("A system-wide equalizer and sound enhancer.")
            .license_type(gtk::License::MitX11)
            .build()
            .present(Some(&c.ui.window));
    });
    app.add_action(&about);

    let quit = gio::SimpleAction::new("quit", None);
    let a = app.clone();
    quit.connect_activate(move |_, _| a.quit());
    app.add_action(&quit);
    app.set_accels_for_action("app.quit", &["<Ctrl>q"]);
    app.set_accels_for_action("window.close", &["<Ctrl>w"]);
}

// ---------------------------------------------------------------- engine control

fn choose_target(ctx: &Ctx) -> Option<String> {
    let st = ctx.state.borrow();
    let known = |n: &str| st.sinks.iter().any(|s| s.name == n);
    st.settings
        .output
        .clone()
        .filter(|n| known(n))
        .or_else(|| engine::default_sink().filter(|n| known(n)))
        .or_else(|| st.sinks.first().map(|s| s.name.clone()))
}

fn enable(ctx: &Ctx) {
    refresh_outputs(ctx, engine::list_sinks());
    let Some(target) = choose_target(ctx) else {
        toast(ctx, "No audio output device found");
        return;
    };
    let result = {
        let mut st = ctx.state.borrow_mut();
        let s = st.settings.clone();
        st.engine.start(&s, &target)
    };
    if let Err(e) = result {
        ctx.state.borrow_mut().settings.enabled = false;
        toast(ctx, &engine::start_error(&e));
        update_power(ctx);
        return;
    }
    let generation = {
        let mut st = ctx.state.borrow_mut();
        st.settings.enabled = true;
        st.settings.output = Some(target.clone());
        st.active_target = Some(target);
        st.generation += 1;
        let _ = st.settings.save();
        st.generation
    };
    let warning = ctx.state.borrow_mut().engine.take_warning();
    if let Some(w) = warning {
        toast(ctx, &w);
    }
    update_power(ctx);
    start_viz(ctx);
    ctx.ui.graph.queue_draw();
    ctx.ui.status.set_text("Starting…");

    let c = ctx.clone();
    glib::spawn_future_local(async move {
        let ready = gio::spawn_blocking(|| {
            engine::wait_for_node(engine::SINK_NAME, Duration::from_secs(4))
        })
        .await
        .unwrap_or(false);
        if c.state.borrow().generation != generation {
            return; // turned off or restarted meanwhile
        }
        if ready {
            engine::set_default_sink(engine::SINK_NAME);
        } else {
            let mut st = c.state.borrow_mut();
            st.engine.stop();
            st.settings.enabled = false;
            st.active_target = None;
            drop(st);
            toast(&c, "The equalizer could not start. Is PipeWire running?");
        }
        update_power(&c);
    });
}

fn disable(ctx: &Ctx) {
    let target = {
        let mut st = ctx.state.borrow_mut();
        st.engine.stop();
        st.settings.enabled = false;
        st.generation += 1;
        let _ = st.settings.save();
        st.active_target.take().or_else(|| st.settings.output.clone())
    };
    if let Some(t) = target {
        engine::set_default_sink(&t);
    }
    update_power(ctx);
    ctx.ui.graph.queue_draw();
}

fn start_viz(ctx: &Ctx) {
    if !ctx.ui.window.is_visible() && std::env::var_os("RESONA_SNAPSHOT").is_none() {
        return;
    }
    let target = {
        let st = ctx.state.borrow();
        st.active_target.clone().or_else(|| st.settings.output.clone())
    }
    .or_else(|| engine::default_sink().filter(|n| n != engine::SINK_NAME));
    if let Some(t) = target {
        ctx.state.borrow_mut().viz.start(&t);
    }
}

/// Re-scan devices every few seconds, so Bluetooth speakers that connect or
/// drop out show up without a restart, and notice if the engine died.
fn watch_devices(ctx: &Ctx) {
    let c = ctx.clone();
    glib::timeout_add_seconds_local(3, move || {
        let crashed = {
            let mut st = c.state.borrow_mut();
            st.settings.enabled && st.active_target.is_some() && !st.engine.is_running()
        };
        if crashed {
            disable(&c);
            toast(&c, "The audio engine stopped unexpectedly");
        }
        let c2 = c.clone();
        glib::spawn_future_local(async move {
            if let Ok(sinks) = gio::spawn_blocking(engine::list_sinks).await {
                if sinks != c2.state.borrow().sinks {
                    refresh_outputs(&c2, sinks);
                }
            }
        });
        glib::ControlFlow::Continue
    });
}

/// Feed captured levels into the scrolling visualizer about 60 times a second.
fn start_ticks(ctx: &Ctx) {
    let c = ctx.clone();
    glib::timeout_add_local(Duration::from_millis(16), move || {
        if !c.ui.window.is_visible() || !c.ui.visualizer.is_drawable() {
            return glib::ControlFlow::Continue;
        }
        let mut st = c.state.borrow_mut();
        let levels = st.viz.drain();
        if levels.is_empty() {
            if st.last_level.elapsed() > Duration::from_millis(120) {
                st.history.push_back(0.0);
            }
        } else {
            st.last_level = Instant::now();
            st.history.extend(levels);
        }
        while st.history.len() > 600 {
            st.history.pop_front();
        }
        drop(st);
        c.ui.visualizer.queue_draw();
        glib::ControlFlow::Continue
    });
}

// ---------------------------------------------------------------- UI sync

fn changed(ctx: &Ctx) {
    update_knob_labels(ctx);
    ctx.ui.graph.queue_draw();
    for k in &ctx.ui.knobs {
        k.queue_draw();
    }
    if ctx.ui.flush_pending.replace(true) {
        return;
    }
    let c = ctx.clone();
    glib::timeout_add_local_once(Duration::from_millis(40), move || {
        c.ui.flush_pending.set(false);
        let mut st = c.state.borrow_mut();
        let s = st.settings.clone();
        st.engine.push_controls(&s);
        let _ = s.save();
    });
}

fn sync_ui(ctx: &Ctx) {
    let s = ctx.state.borrow().settings.clone();
    ctx.ui.syncing.set(true);
    for (i, scale) in ctx.ui.fx.iter().enumerate() {
        scale.set_value(fx_value(&s.fx, i));
    }
    ctx.ui.syncing.set(false);
    rebuild_presets(ctx);
    update_knob_labels(ctx);
    update_power(ctx);
    apply_compact(ctx);
    ctx.ui.graph.queue_draw();
    for k in &ctx.ui.knobs {
        k.queue_draw();
    }
}

fn update_knob_labels(ctx: &Ctx) {
    let s = &ctx.state.borrow().settings;
    for (label, f) in ctx.ui.knob_labels.iter().zip(s.freqs) {
        label.set_text(&format_freq(f));
    }
}

fn apply_compact(ctx: &Ctx) {
    let compact = ctx.state.borrow().settings.compact;
    for w in &ctx.ui.expanded {
        w.set_visible(!compact);
    }
    let b = &ctx.ui.compact_button;
    b.set_icon_name(if compact { "view-fullscreen-symbolic" } else { "view-restore-symbolic" });
    b.set_tooltip_text(Some(if compact { "Full view" } else { "Compact view" }));
    let width = ctx.ui.window.width().max(640);
    ctx.ui.window.set_default_size(width, if compact { 260 } else { 720 });
}

fn update_power(ctx: &Ctx) {
    let st = ctx.state.borrow();
    let on = st.settings.enabled;
    let device = st
        .active_target
        .as_ref()
        .or(st.settings.output.as_ref())
        .and_then(|t| st.sinks.iter().find(|s| &s.name == t))
        .map(|s| s.description.clone());
    let text = match (on, device) {
        (true, Some(d)) => format!("ON · {d}"),
        (true, None) => "ON".into(),
        (false, _) => "OFF".into(),
    };
    for w in [ctx.ui.power.upcast_ref::<gtk::Widget>(), ctx.ui.status.upcast_ref()] {
        if on {
            w.add_css_class("on");
        } else {
            w.remove_css_class("on");
        }
    }
    ctx.ui.status.set_text(&text);
}

fn rebuild_presets(ctx: &Ctx) {
    let (names, current) = {
        let s = &ctx.state.borrow().settings;
        let mut names: Vec<String> = builtin_presets().iter().map(|(n, _)| n.to_string()).collect();
        names.extend(s.user_presets.keys().cloned());
        names.push(CUSTOM.into());
        (names, s.preset.clone())
    };
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    ctx.ui.syncing.set(true);
    ctx.ui.preset.set_model(Some(&gtk::StringList::new(&refs)));
    *ctx.ui.preset_names.borrow_mut() = names;
    ctx.ui.syncing.set(false);
    select_preset(ctx, &current);
}

fn select_preset(ctx: &Ctx, name: &str) {
    let names = ctx.ui.preset_names.borrow();
    let idx = names
        .iter()
        .position(|n| n == name)
        .or_else(|| names.iter().position(|n| n == CUSTOM))
        .unwrap_or(0);
    ctx.ui.syncing.set(true);
    ctx.ui.preset.set_selected(idx as u32);
    ctx.ui.syncing.set(false);
}

fn refresh_outputs(ctx: &Ctx, sinks: Vec<Sink>) {
    let refs: Vec<&str> = sinks.iter().map(|s| s.description.as_str()).collect();
    let model = gtk::StringList::new(&refs);
    let wanted = {
        let st = ctx.state.borrow();
        st.active_target.clone().or_else(|| st.settings.output.clone())
    }
    .or_else(|| engine::default_sink().filter(|n| n != engine::SINK_NAME));
    let idx = wanted.and_then(|w| sinks.iter().position(|s| s.name == w));
    ctx.state.borrow_mut().sinks = sinks;
    ctx.ui.syncing.set(true);
    ctx.ui.output.set_model(Some(&model));
    ctx.ui.output.set_selected(idx.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
    ctx.ui.syncing.set(false);
    update_power(ctx);
}

fn toast(ctx: &Ctx, msg: &str) {
    ctx.ui.toasts.add_toast(adw::Toast::new(msg));
}

fn save_preset_dialog(ctx: &Ctx) {
    let entry = gtk::Entry::builder()
        .placeholder_text("Preset name")
        .activates_default(true)
        .build();
    let dialog = adw::AlertDialog::new(
        Some("Save Preset"),
        Some("Save the current band settings as a preset."),
    );
    dialog.set_extra_child(Some(&entry));
    dialog.add_responses(&[("cancel", "_Cancel"), ("save", "_Save")]);
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");
    let c = ctx.clone();
    dialog.connect_response(None, move |_, response| {
        if response != "save" {
            return;
        }
        let name = entry.text().trim().to_string();
        if name.is_empty() || name == CUSTOM || builtin_presets().iter().any(|(n, _)| *n == name) {
            toast(&c, "Choose a name that isn’t already a built-in preset");
            return;
        }
        {
            let mut st = c.state.borrow_mut();
            let gains = st.settings.gains;
            st.settings.user_presets.insert(name.clone(), gains);
            st.settings.preset = name.clone();
            let _ = st.settings.save();
        }
        rebuild_presets(&c);
        toast(&c, &format!("Saved preset “{name}”"));
    });
    dialog.present(Some(&ctx.ui.window));
}

// ---------------------------------------------------------------- drawing

fn set_green(cr: &cairo::Context, alpha: f64) {
    cr.set_source_rgba(GREEN.0, GREEN.1, GREEN.2, alpha);
}

fn draw_visualizer(ctx: &Ctx, cr: &cairo::Context, w: f64, h: f64) {
    let st = ctx.state.borrow();
    let (bar, gap) = (3.0, 2.0);
    let n = (w / (bar + gap)) as usize;
    let mid = h / 2.0;
    let grad = cairo::LinearGradient::new(0.0, 0.0, 0.0, h);
    grad.add_color_stop_rgb(0.0, 0.09, 0.42, 0.16);
    grad.add_color_stop_rgb(0.5, 0.45, 1.0, 0.50);
    grad.add_color_stop_rgb(1.0, 0.09, 0.42, 0.16);
    let _ = cr.set_source(&grad);
    let len = st.history.len();
    for i in 0..n {
        let v = if i < len { st.history[len - 1 - i] as f64 } else { 0.0 };
        let amp = (v.powf(0.6) * 1.35).min(1.0);
        let bh = (amp * (mid - 2.0)).max(1.0);
        let x = w - (i + 1) as f64 * (bar + gap);
        cr.rectangle(x, mid - bh, bar, bh * 2.0);
    }
    let _ = cr.fill();
}

fn draw_graph(ctx: &Ctx, cr: &cairo::Context, w: f64, h: f64) {
    let st = ctx.state.borrow();
    let s = &st.settings;
    let g = Geom::new(w, h);
    let a = if s.enabled { 1.0 } else { 0.5 };
    let bottom = g.t + g.h;

    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(9.5);
    cr.set_line_width(1.0);
    for db in [-12.0, -6.0, 0.0, 6.0, 12.0] {
        let y = g.y(db).round() + 0.5;
        cr.set_source_rgba(1.0, 1.0, 1.0, if db == 0.0 { 0.12 } else { 0.05 });
        cr.move_to(g.l, y);
        cr.line_to(g.l + g.w, y);
        let _ = cr.stroke();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
        cr.move_to(0.0, y + 3.0);
        let _ = cr.show_text(&format!("{db:+.0}"));
    }
    for &f in &s.freqs {
        let x = g.x(f).round() + 0.5;
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.05);
        cr.move_to(x, g.t);
        cr.line_to(x, bottom);
        let _ = cr.stroke();
    }

    // Real frequency response of the whole chain, filled to the bottom.
    let n = 300;
    let pts: Vec<(f64, f64)> = (0..=n)
        .map(|i| {
            let x = g.l + g.w * i as f64 / n as f64;
            (x, g.y(dsp::response_db(s, g.f(x))))
        })
        .collect();
    let grad = cairo::LinearGradient::new(0.0, g.t, 0.0, bottom);
    grad.add_color_stop_rgba(0.0, GREEN.0, GREEN.1, GREEN.2, 0.50 * a);
    grad.add_color_stop_rgba(1.0, GREEN.0, GREEN.1, GREEN.2, 0.0);
    cr.move_to(pts[0].0, bottom);
    for &(x, y) in &pts {
        cr.line_to(x, y);
    }
    cr.line_to(pts[n].0, bottom);
    cr.close_path();
    let _ = cr.set_source(&grad);
    let _ = cr.fill();
    set_green(cr, a);
    cr.set_line_width(2.2);
    cr.move_to(pts[0].0, pts[0].1);
    for &(x, y) in &pts[1..] {
        cr.line_to(x, y);
    }
    let _ = cr.stroke();

    // Band handles.
    for i in 0..10 {
        let (x, y) = (g.x(s.freqs[i]), g.y(s.gains[i]));
        let active = st.drag_band == Some(i) || st.hover_band == Some(i);
        if active {
            set_green(cr, 0.22);
            cr.arc(x, y, 14.0, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        cr.arc(x, y, 7.0, 0.0, 2.0 * PI);
        if active {
            set_green(cr, 1.0);
        } else {
            cr.set_source_rgb(0.09, 0.10, 0.10);
        }
        let _ = cr.fill_preserve();
        set_green(cr, a);
        cr.set_line_width(2.5);
        let _ = cr.stroke();
    }
    if let Some(i) = st.drag_band.or(st.hover_band) {
        let (x, y) = (g.x(s.freqs[i]), g.y(s.gains[i]));
        let text = format!("{:+.1} dB", s.gains[i]);
        cr.set_font_size(11.0);
        let tw = cr.text_extents(&text).map(|e| e.width()).unwrap_or(40.0);
        let tx = (x - tw / 2.0).clamp(g.l, g.l + g.w - tw);
        let ty = if y < g.t + 26.0 { y + 28.0 } else { y - 18.0 };
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
        cr.move_to(tx, ty);
        let _ = cr.show_text(&text);
    }
}

fn draw_knob(ctx: &Ctx, i: usize, cr: &cairo::Context, w: f64, h: f64) {
    let st = ctx.state.borrow();
    let pos = knob_pos(&st.settings, i);
    let active = st.knob_drag.map(|(k, _)| k) == Some(i);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let r = w.min(h) / 2.0 - 4.0;
    let a0 = 0.75 * PI;
    let sweep = 1.5 * PI;
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_width(4.0);
    cr.set_source_rgb(0.23, 0.25, 0.24);
    cr.arc(cx, cy, r, a0, a0 + sweep);
    let _ = cr.stroke();
    if active {
        set_green(cr, 0.25);
        cr.set_line_width(8.0);
        cr.arc(cx, cy, r, a0, a0 + sweep * pos.max(0.001));
        let _ = cr.stroke();
        cr.set_line_width(4.0);
    }
    set_green(cr, 1.0);
    cr.arc(cx, cy, r, a0, a0 + sweep * pos.max(0.001));
    let _ = cr.stroke();
    let ang = a0 + sweep * pos;
    cr.set_source_rgb(0.85, 0.95, 0.87);
    cr.arc(cx + (r - 7.0) * ang.cos(), cy + (r - 7.0) * ang.sin(), 2.2, 0.0, 2.0 * PI);
    let _ = cr.fill();
}
