#![forbid(unsafe_code)]
//! A tutorial session writes only into its own temporary folder (TD-90).
//!
//! This binary holds one test because it changes the process's current
//! directory, which every other test in the same process would share.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use secs_service::{Deps, EventSink, NoEvents, Service};
use secs_types::ipc::*;
use support::{Events, finished_result};

fn call(service: &Service, request: Request, events: Arc<dyn EventSink>) -> Response {
    match service.call(request, events) {
        Envelope::Ok(response) => *response,
        Envelope::Err(error) => panic!("{error:?}"),
    }
}

fn tutorial(service: &Service) -> ProjectInfo {
    // As the screen starts it (`apps/secs2r/ui/src/state/session.ts`).
    let Response::ProjectNew(info) = call(
        service,
        Request::ProjectNew(ProjectNewParams {
            path: String::new(),
            preset: "7.1.4".into(),
            sub_count: 3,
            sample: true,
            tutorial: true,
        }),
        Arc::new(NoEvents),
    ) else {
        panic!()
    };
    info
}

fn tutorial_folders(app_data: &Path) -> Vec<PathBuf> {
    let prefix = format!("secs2r-tutorial-{}-", std::process::id());
    let mut folders: Vec<_> = fs::read_dir(app_data.join("tutorial"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(&prefix))
        })
        .collect();
    folders.sort();
    folders
}

#[test]
fn tutorial_measurements_and_results_stay_in_a_temporary_folder_removed_with_the_session() {
    let base = std::env::temp_dir();
    let cwd = base.join(format!("secs-tutorial-cwd-{}", std::process::id()));
    let other = base.join(format!("secs-tutorial-other-{}.secs", std::process::id()));
    let app_data = base.join(format!("secs-tutorial-app-data-{}", std::process::id()));
    let _ = fs::remove_dir_all(&cwd);
    let _ = fs::remove_dir_all(&app_data);
    fs::create_dir_all(&cwd).unwrap();
    std::env::set_current_dir(&cwd).unwrap();

    let service = Service::new(Deps {
        app_data_path: app_data.clone(),
        ..Deps::default()
    });
    let info = tutorial(&service);
    assert!(info.tutorial);
    assert_eq!(info.path, "", "the given path is reported back");
    let events = Arc::new(Events::default());
    let Response::SampleLoad(loaded) = call(
        &service,
        Request::SampleLoad(SampleLoadParams { positions: None }),
        events.clone(),
    ) else {
        panic!()
    };
    finished_result(events.wait(loaded.job, Duration::from_secs(300)));
    let Response::Calibrate(calibrated) = call(
        &service,
        Request::Calibrate(CalibrateParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    finished_result(events.wait(calibrated.job, Duration::from_secs(300)));
    let written: Vec<_> = fs::read_dir(&cwd)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(
        written.is_empty(),
        "the tutorial wrote into the current folder: {written:?}"
    );
    let Response::Results(results) = call(&service, Request::Results, Arc::new(NoEvents)) else {
        panic!()
    };
    assert!(results.calibration.is_some());

    let folders = tutorial_folders(&app_data);
    assert_eq!(folders.len(), 1, "{folders:?}");
    let folder = &folders[0];
    assert!(
        folder
            .join("tutorial.irs")
            .join("secs_run_cache.json")
            .is_file()
    );
    assert!(
        fs::read_dir(folder.join("tutorial.irs"))
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.path().extension().is_some_and(|ext| ext == "wav"))
    );

    // Replacing the session removes its folder.
    call(
        &service,
        Request::ProjectNew(ProjectNewParams {
            path: other.to_string_lossy().into_owned(),
            preset: "2.0".into(),
            sub_count: 0,
            sample: false,
            tutorial: false,
        }),
        Arc::new(NoEvents),
    );
    assert!(!folder.exists(), "replaced tutorial folder is still there");

    // So does ending the service while a tutorial is open.
    tutorial(&service);
    let second = tutorial_folders(&app_data);
    assert_eq!(second.len(), 1, "{second:?}");
    drop(service);
    assert!(!second[0].exists(), "tutorial folder outlived the service");

    std::env::set_current_dir(&base).unwrap();
    fs::remove_dir_all(&cwd).unwrap();
    let _ = fs::remove_file(&other);
    let _ = fs::remove_dir_all(other.with_extension("irs"));
    let _ = fs::remove_dir_all(app_data);
}
