#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod store;

use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use chrono::Local;
use serde_json::Value;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::NewWindowResponse,
    AppHandle, Emitter, LogicalSize, Manager, State, Url, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use store::{PlanInput, Store};

const MAIN: &str = "main";
const REMINDER: &str = "reminder";
const DATA_CHANGED: &str = "workbench-data-changed";
const BACKUPS_CHANGED: &str = "workbench-backups-changed";
type Command<T> = std::result::Result<T, String>;

fn main_only(window: &WebviewWindow) -> Command<()> {
    if window.label() != MAIN {
        return Err("无效的工作台请求。".into());
    }
    Ok(())
}

fn store_for<'a>(
    window: &WebviewWindow,
    store: &'a State<'_, Mutex<Store>>,
) -> Command<MutexGuard<'a, Store>> {
    main_only(window)?;
    store.lock().map_err(message)
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[tauri::command]
fn read_data(window: WebviewWindow, store: State<Mutex<Store>>) -> Command<Value> {
    store_for(&window, &store)?.data().map_err(message)
}

#[tauri::command]
fn write_data(
    window: WebviewWindow,
    store: State<Mutex<Store>>,
    data: Value,
    restore: bool,
) -> Command<()> {
    store_for(&window, &store)?
        .save(data, restore)
        .map_err(message)
}

#[tauri::command]
fn read_backups(window: WebviewWindow, store: State<Mutex<Store>>) -> Command<Value> {
    store_for(&window, &store)?.backups().map_err(message)
}

#[tauri::command]
fn save_plan(window: WebviewWindow, store: State<Mutex<Store>>, plan: PlanInput) -> Command<Value> {
    let mut store = store_for(&window, &store)?;
    store.set_plan(plan).map_err(message)?;
    store.backups().map_err(message)
}

#[tauri::command]
fn make_backup(window: WebviewWindow, store: State<Mutex<Store>>) -> Command<Value> {
    let mut store = store_for(&window, &store)?;
    store.backup(None).map_err(message)?;
    store.backups().map_err(message)
}

#[tauri::command]
async fn export_backup(window: WebviewWindow, snapshot: Value) -> Command<bool> {
    main_only(&window)?;
    let snapshot = store::validate(snapshot).map_err(message)?;
    let stamp = Local::now().format("%Y-%m-%d").to_string();
    let Some(file) = window
        .app_handle()
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("导出工作台数据")
        .set_file_name(format!("牛马工作台备份-{stamp}.json"))
        .add_filter("JSON 备份", &["json"])
        .blocking_save_file()
    else {
        return Ok(false);
    };
    let path = file.into_path().map_err(message)?;
    std::fs::write(path, serde_json::to_vec_pretty(&snapshot).map_err(message)?)
        .map_err(message)?;
    Ok(true)
}

#[tauri::command]
fn open_link(window: WebviewWindow, url: String) -> Command<()> {
    main_only(&window)?;
    if !store::external_url(&url) {
        return Err("无效的应用地址。".into());
    }
    window
        .app_handle()
        .opener()
        .open_url(url, None::<&str>)
        .map_err(message)
}

#[tauri::command]
fn control_window(window: WebviewWindow, action: &str) -> Command<()> {
    main_only(&window)?;
    match action {
        "close" => window.hide(),
        "minimize" => window.minimize(),
        "maximize" if window.is_maximized().map_err(message)? => window.unmaximize(),
        "maximize" => window.maximize(),
        _ => return Err("无效的窗口操作。".into()),
    }
    .map_err(message)
}

#[tauri::command]
fn resize_window(window: WebviewWindow, width: u32, height: u32) -> Command<()> {
    main_only(&window)?;
    if window.is_maximized().map_err(message)? || window.is_fullscreen().map_err(message)? {
        return Ok(());
    }
    window
        .set_size(LogicalSize::new(
            width.clamp(475, 8192),
            height.clamp(500, 8192),
        ))
        .map_err(message)
}

#[tauri::command]
fn dismiss_reminder(window: WebviewWindow) -> Command<()> {
    if window.label() != REMINDER {
        return Err("无效的提醒窗口请求。".into());
    }
    window.close().map_err(message)
}

fn allow_navigation(app: &AppHandle) -> impl Fn(&Url) -> bool + 'static {
    let dev_origin = if cfg!(debug_assertions) {
        app.config().build.dev_url.as_ref().map(Url::origin)
    } else {
        None
    };
    move |url| {
        matches!(
            (url.scheme(), url.host_str()),
            ("tauri", Some("localhost")) | ("http", Some("tauri.localhost"))
        ) || dev_origin
            .as_ref()
            .is_some_and(|origin| *origin == url.origin())
    }
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn show_alert(app: &AppHandle, titles: &[String]) -> store::Result<()> {
    let mut route = Url::parse("http://localhost/reminder.html")?;
    route
        .query_pairs_mut()
        .append_pair("titles", &serde_json::to_string(titles)?);
    let height = (175 + titles.len() * 27).min(450) as f64;
    let mut builder = WebviewWindowBuilder::new(
        app,
        REMINDER,
        WebviewUrl::App(format!("reminder.html?{}", route.query().unwrap_or_default()).into()),
    )
    .title("牛马工作台 · 待办提醒")
    .inner_size(390.0, height)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .focused(false)
    .on_navigation(allow_navigation(app))
    .on_new_window(|_, _| NewWindowResponse::Deny);
    let monitor = app.cursor_position().ok().and_then(|position| {
        app.monitor_from_point(position.x, position.y)
            .ok()
            .flatten()
    });
    if let Some(monitor) = monitor.or(app.primary_monitor()?) {
        let area = monitor.work_area();
        let scale = monitor.scale_factor();
        let x = (f64::from(area.position.x) + f64::from(area.size.width)) / scale;
        let y = (f64::from(area.position.y) + f64::from(area.size.height)) / scale;
        builder = builder.position(x - 408.0, y - height - 18.0);
    }
    let window = builder.build()?;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(25));
        let _ = window.close();
    });
    Ok(())
}

fn tick(app: &AppHandle) -> store::Result<()> {
    let state = app.state::<Mutex<Store>>();
    let mut store = state.lock().map_err(message)?;
    let now = Local::now();
    let was_failed = store.backup_failed;
    match store.check_backup(now) {
        Ok(true) => app.emit_to(MAIN, BACKUPS_CHANGED, ())?,
        Ok(false) => (),
        Err(error) if !was_failed => {
            eprintln!("定时备份失败: {error}");
            store.backup_failed = true;
            app.emit_to(MAIN, BACKUPS_CHANGED, ())?;
        }
        Err(_) => (),
    }
    if app.get_webview_window(REMINDER).is_none() {
        let (data, titles) = store.pending_alerts(now.timestamp_millis())?;
        if !titles.is_empty() {
            drop(store);
            show_alert(app, &titles)?;
            state.lock().map_err(message)?.record_alerts(&data)?;
            app.emit_to(MAIN, DATA_CHANGED, ())?;
        }
    }
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_main(app)
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            read_data,
            write_data,
            read_backups,
            save_plan,
            make_backup,
            export_backup,
            open_link,
            control_window,
            resize_window,
            dismiss_reminder
        ])
        .on_window_event(|window, event| {
            if window.label() == MAIN {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .setup(|app| {
            let test_dir = std::env::args_os().find_map(|argument| {
                argument
                    .to_str()?
                    .strip_prefix("--user-data-dir=")
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
            });
            let dir = match test_dir {
                Some(path) => std::path::absolute(path)?,
                None => app.path().app_data_dir()?,
            };
            std::fs::create_dir_all(&dir)?;
            let store = Store::open(&dir.join("workbench.sqlite"))
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            app.manage(Mutex::new(store));
            let open = MenuItem::with_id(app, "open", "打开工作台", true, None::<&str>)?;
            let exit = MenuItem::with_id(app, "exit", "退出工作台", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &exit])?;
            let mut tray = TrayIconBuilder::new()
                .menu(&menu)
                .show_menu_on_left_click(false)
                .tooltip("牛马工作台预览 · 提醒与备份")
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_main(app),
                    "exit" => app.exit(0),
                    _ => (),
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .on_navigation(allow_navigation(app.handle()))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            let handle = app.handle().clone();
            std::thread::spawn(move || loop {
                if let Err(error) = tick(&handle) {
                    eprintln!("检查本地提醒失败: {error}");
                }
                std::thread::sleep(Duration::from_secs(3));
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("牛马工作台预览启动失败")
        .run(|_app, _event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                show_main(_app);
            }
        });
}
