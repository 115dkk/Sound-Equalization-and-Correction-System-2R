#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
// Release builds are GUI-subsystem executables: no console window behind the
// app on Windows. release.yml checks the PE subsystem of the packed exe.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! SECS 2R desktop app.
//!
//! A thin shell: one command, `secs_call`, hands the screen's request to
//! [`secs_service::Service`] and returns its envelope. The command never
//! rejects; failures travel inside the envelope (docs/adr/0003). The only
//! other command reports the bundle self-test (`self_test`) and does nothing
//! unless `SECS2R_SELF_TEST` armed one.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

mod applog;
mod host;
mod icon;
mod local_api;
mod self_test;
mod update;

use secs_service::{EventSink, LogLevel, NoEvents, Service, SettingsEffect};
use secs_types::ipc::{Envelope, ErrorCode, IpcError, JobEvent, Request, Response};
use tauri::{AppHandle, Manager, Webview, ipc::JavaScriptChannelId};

#[derive(Clone)]
struct EventChannel(tauri::ipc::Channel<JobEvent>);

impl fmt::Debug for EventChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("EventChannel").field(&self.0.id()).finish()
    }
}

impl EventSink for EventChannel {
    fn send(&self, event: JobEvent) {
        let _ = self.0.send(event);
    }
}

struct IconSettingsEffect(AppHandle);

impl fmt::Debug for IconSettingsEffect {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("IconSettingsEffect")
    }
}

impl SettingsEffect for IconSettingsEffect {
    fn changed(
        &self,
        previous: &secs_types::ipc::AppSettings,
        next: &secs_types::ipc::AppSettings,
    ) {
        if previous.icon != next.icon {
            icon::show(&self.0, next.icon);
        }
    }
}

struct LocalApiSettingsEffect(AppHandle);

impl fmt::Debug for LocalApiSettingsEffect {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LocalApiSettingsEffect")
    }
}

impl SettingsEffect for LocalApiSettingsEffect {
    fn changed(
        &self,
        previous: &secs_types::ipc::AppSettings,
        next: &secs_types::ipc::AppSettings,
    ) {
        if previous.local_api != next.local_api {
            self.0
                .state::<local_api::Manager>()
                .apply_settings(previous.local_api, next.local_api);
        }
    }
}

/// The one IPC command. `request` stays unparsed (and optional) JSON here so
/// a malformed or missing request still yields an envelope instead of a
/// rejected promise.
///
/// A command without `async` runs on the main thread, where a blocking file
/// dialog (the host methods) would freeze the event loop; the call runs on
/// the blocking pool instead.
#[tauri::command]
async fn secs_call(
    app: AppHandle,
    webview: Webview,
    request: Option<serde_json::Value>,
    events: Option<JavaScriptChannelId>,
) -> Envelope {
    let events: Arc<dyn EventSink> = events
        .map(|id| Arc::new(EventChannel(id.channel_on(webview))) as Arc<dyn EventSink>)
        .unwrap_or_else(|| Arc::new(NoEvents));
    let method = request
        .as_ref()
        .and_then(|value| value.get("method"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("<invalid>")
        .to_owned();
    let log = app.state::<applog::AppLog>().inner().clone();
    let join_log = log.clone();
    let join_method = method.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let service = app.state::<Arc<Service>>();
        let envelope = handle(service.as_ref(), request, events);
        if let Envelope::Err(error) = &envelope {
            log.line(
                applog::Level::Error,
                "request",
                &format!("method={method}{}", applog::error_text(error)),
            );
        }
        envelope
    })
    .await
    .unwrap_or_else(|error| {
        let detail = error.to_string();
        join_log.line(
            applog::Level::Error,
            "request",
            &format!(
                "method={join_method} error_code=Internal message={}",
                applog::log_value(&detail)
            ),
        );
        Envelope::Err(IpcError::new(ErrorCode::Internal, detail))
    })
}

fn handle(
    service: &Service,
    request: Option<serde_json::Value>,
    events: Arc<dyn EventSink>,
) -> Envelope {
    match request {
        Some(request) => service.call_value(request, events),
        None => Envelope::Err(IpcError::new(
            ErrorCode::InvalidRequest,
            "secs_call needs a `request` argument",
        )),
    }
}

#[cfg(target_os = "macos")]
fn app_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, MenuItemKind};

    // Tauri's own Quit ends the process without a close request, and with it
    // the question about unsaved changes. Tauri 2.13 puts it last in the first
    // submenu. Everything else stays: without the Edit menu, copy, paste and
    // undo would not work in text fields.
    let menu = Menu::default(app)?;
    let items = menu.items()?;
    let submenu = items
        .first()
        .and_then(MenuItemKind::as_submenu)
        .ok_or_else(|| std::io::Error::other("missing application menu"))?;
    let index = submenu
        .items()?
        .len()
        .checked_sub(1)
        .ok_or_else(|| std::io::Error::other("missing Quit item"))?;
    submenu.remove_at(index)?;
    submenu.append(&MenuItem::with_id(
        app,
        "quit",
        format!("Quit {}", app.package_info().name),
        true,
        Some("CmdOrCtrl+Q"),
    )?)?;
    Ok(menu)
}

/// Quit from the menu, asked of the window like its close button.
#[cfg(any(target_os = "macos", test))]
fn quit<R: tauri::Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        // Raises CloseRequested; destroy() would not.
        let _ = window.close();
    } else {
        app.exit(0);
    }
}

fn main() {
    let context = tauri::generate_context!();
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(app_menu).on_menu_event(|app, event| {
        if event.id() == "quit" {
            quit(app);
        }
    });
    builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .setup(|app| {
            let handle = app.handle().clone();
            let config_dir = app.path().app_config_dir()?;
            // Once setup is over, the updater sees this process when it
            // counts copies. Until then, do not race its installer launch.
            #[cfg(windows)]
            let _starting = secs_sys::host::begin_app_start(&config_dir)?;
            let log_dir = config_dir.join("logs");
            let log = applog::AppLog::open(&log_dir);
            let previous_hook = std::panic::take_hook();
            let panic_log = log.clone();
            std::panic::set_hook(Box::new(move |info| {
                let message = info
                    .payload()
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| {
                        info.payload()
                            .downcast_ref::<&str>()
                            .map(|value| (*value).to_owned())
                    })
                    .unwrap_or_else(|| "non-string panic payload".into());
                let location = info.location().map_or_else(
                    || "unknown".into(),
                    |location| {
                        format!(
                            "{}:{}:{}",
                            location.file(),
                            location.line(),
                            location.column()
                        )
                    },
                );
                panic_log.line(
                    applog::Level::Error,
                    "panic",
                    &format!(
                        "message={} location={} backtrace={}",
                        applog::log_value(&message),
                        location,
                        std::backtrace::Backtrace::force_capture()
                    ),
                );
                previous_hook(info);
            }));
            let update_log = log.clone();
            let updates = Arc::new(update::TauriUpdates::new(
                handle.clone(),
                &config_dir,
                Arc::new(move |level, text| {
                    let level = match level {
                        LogLevel::Warn => applog::Level::Warn,
                        LogLevel::Error => applog::Level::Error,
                    };
                    update_log.line(level, "update", text);
                }),
            ));
            let hub = secs_local_api::EventHub::default();
            let observer = Arc::new(applog::FanOut {
                first: Arc::new(hub.clone()),
                second: Arc::new(log.clone()),
            });
            let service_log = log.clone();
            let current = secs_sys::embed::application_executable()
                .map_err(|error| std::io::Error::other(error.detail))?;
            let mut deps = secs_sys::embed::native_deps(secs_sys::embed::NativeEmbedding {
                app_version: env!("CARGO_PKG_VERSION").into(),
                app_data_path: config_dir.clone(),
                shell: Some(secs_sys::embed::ShellAutostart::new(
                    secs_sys::embed::shell_executable(&current),
                )),
            });
            deps.acceleration = Arc::new(secs_gpu::select);
            deps.host = Arc::new(host::TauriHost::new(handle.clone()));
            deps.observer = observer;
            deps.app_settings_path = Some(config_dir.join("settings.json"));
            deps.log_dir = Some(log_dir);
            deps.log = Arc::new(move |level, scope, text| {
                let level = match level {
                    secs_service::LogLevel::Warn => applog::Level::Warn,
                    secs_service::LogLevel::Error => applog::Level::Error,
                };
                service_log.line(level, scope, text);
            });
            deps.updates = updates.clone();
            let service = Arc::new(Service::new(deps));
            let start_service = service.clone();
            let start_log = log.clone();
            let _ = std::thread::Builder::new()
                .name("secs2r-start-log".into())
                .spawn(move || {
                    let compute =
                        match start_service.call(Request::ComputeStatus, Arc::new(NoEvents)) {
                            Envelope::Ok(response) => match *response {
                                Response::ComputeStatus(status) => status.device.map_or_else(
                                    || format!("{:?}", status.selected),
                                    |device| device.name,
                                ),
                                _ => unreachable!("compute_status response matches its request"),
                            },
                            Envelope::Err(_) => "unknown".into(),
                        };
                    start_log.line(
                        applog::Level::Info,
                        "app",
                        &format!(
                            "started version={} os={} arch={} compute={}",
                            env!("CARGO_PKG_VERSION"),
                            std::env::consts::OS,
                            std::env::consts::ARCH,
                            compute
                        ),
                    );
                });
            let local_api =
                local_api::Manager::new(config_dir, service.clone(), hub, handle, log.clone());
            app.manage(log);
            app.manage(service.clone());
            app.manage(local_api);
            app.manage(icon::Shown::default());
            service.register_settings_effect(Arc::new(IconSettingsEffect(app.handle().clone())));
            service
                .register_settings_effect(Arc::new(LocalApiSettingsEffect(app.handle().clone())));
            if let Envelope::Ok(response) =
                service.call(Request::AppSettingsGet, Arc::new(NoEvents))
                && let Response::AppSettingsGet(settings) = *response
            {
                updates.start(settings.updates);
                icon::show(app.handle(), settings.icon);
                app.state::<local_api::Manager>()
                    .startup(settings.local_api);
            }
            app.manage(updates);
            self_test::arm(app);
            Ok(())
        })
        .on_page_load(self_test::on_page_load)
        // The screen may answer a close request with "save first?" and keep
        // the window, so jobs stop only once the window is really gone (as
        // upstream stops monitors, measurement and computation on close,
        // waiting up to 3 s for the device).
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                let _ = window
                    .state::<Arc<Service>>()
                    .shutdown(Duration::from_secs(3));
            }
        })
        .invoke_handler(tauri::generate_handler![
            secs_call,
            self_test::secs_self_test_report
        ])
        .build(context)
        .unwrap_or_else(|error| {
            eprintln!("SECS 2R could not start: {error}");
            std::process::exit(1);
        })
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                // Before the updater: installing on exit ends the process on
                // Windows. An update that restarts the app there skips this
                // event, and the next tutorial removes the folder.
                let service = app.state::<Arc<Service>>();
                // Again after Destroyed, which macOS skips when it ends the
                // app itself (Dock, logout).
                let _ = service.shutdown(Duration::from_secs(3));
                service.close_tutorial();
                app.state::<Arc<update::TauriUpdates>>().on_exit();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_from_the_menu_asks_the_window_first() {
        let app = tauri::test::mock_app();
        let _window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let (send, requests) = std::sync::mpsc::channel();
        app.run(move |app, event| match event {
            tauri::RunEvent::Ready => quit(app),
            tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::CloseRequested { .. },
                ..
            } => send.send(label).unwrap(),
            _ => {}
        });
        assert_eq!(requests.try_iter().collect::<Vec<_>>(), ["main"]);
    }

    #[test]
    fn missing_request_argument_is_an_envelope() {
        let service = Service::new(secs_service::Deps::default());
        let Envelope::Err(error) = handle(&service, None, Arc::new(NoEvents)) else {
            panic!("a missing request must be an error envelope");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert!(matches!(
            handle(
                &service,
                Some(serde_json::json!({"method": "bootstrap"})),
                Arc::new(NoEvents),
            ),
            Envelope::Ok(_)
        ));
    }
}
