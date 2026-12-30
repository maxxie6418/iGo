//! Drive the real settings interactions, replacing only the worker and installer.
use super::*;
use crate::{
    platform::update::{Outcome, parse},
    presentation::UpdateMessage::*,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

pub(super) fn verify(ui: &App, ctl: &presentation::Controller, root: &std::path::Path) {
    let click = |id: &str| ui.invoke_action("option".into(), id.into());
    let row = |id: &str| ui.get_options().iter().find(|row| row.id == id).unwrap();
    let has = |id: &str| ui.get_options().iter().any(|row| row.id == id);
    let select = |id: &str| {
        ui.set_selected(
            ui.get_options()
                .iter()
                .position(|row| row.id == id)
                .unwrap() as i32,
        );
    };
    let send = |message| ctl.update_fixture(ui, message);
    let version = br#"<feed xmlns="http://www.w3.org/2005/Atom"><entry>
        <link href="https://github.com/maxxie6418/iGo/releases/tag/v1.0.1"/>
        </entry></feed>"#;
    ctl.simulate_updates(true);
    press(ui, Key::F1);
    assert!(
        row("check-update")
            .value
            .contains(env!("CARGO_PKG_VERSION"))
    );
    assert!(!has("download-update") && !has("install-update"));
    for (result, expected) in [
        (Outcome::Empty, "暂无发布版本"),
        (Outcome::Current, "暂无新版本"),
        (Outcome::Failed, "检查失败，点击重试"),
    ] {
        click("check-update");
        assert_eq!(row("check-update").value, "正在检查…");
        send(Checked(result));
        assert_eq!(row("check-update").value, expected);
    }
    compose(ui, "检查更新", true);
    assert_eq!(ui.get_options().row_count(), 1);
    select("check-update");
    press(ui, Key::Return);
    send(Checked(parse(version, "1.0.0")));
    assert_eq!(row("download-update").value, "v1.0.1");
    assert!(platform::web::take_test_url().is_none());
    click("view-release");
    assert_eq!(
        platform::web::take_test_url().unwrap(),
        "https://github.com/maxxie6418/iGo/releases/tag/v1.0.1"
    );

    select("download-update");
    press(ui, Key::Return);
    assert_eq!(ui.get_selected(), -1);
    let first = ctl.active_download();
    click("download-update");
    click("check-update");
    assert!(Arc::ptr_eq(&first, &ctl.active_download()));
    send(Progress(first.clone(), 47));
    assert_eq!(row("update-progress").value, "47%");
    click("cancel-update");
    assert!(first.load(Ordering::Acquire));
    ui.invoke_command("clear".into());
    click("download-update");
    let second = ctl.active_download();
    send(Progress(first.clone(), 90));
    send(Downloaded(
        first,
        Ok(Box::new(|| panic!("cancelled installer ran"))),
    ));
    assert_eq!(row("update-progress").value, "0%");
    send(Downloaded(second, Err("验签失败".into())));
    assert_eq!(row("download-update").value, "验签失败");
    assert!(!has("install-update"));

    click("download-update");
    let token = ctl.active_download();
    send(Progress(token.clone(), 100));
    assert_eq!(row("update-progress").label, "正在验证更新");
    assert!(!has("install-update"));
    select("cancel-update");
    send(Downloaded(
        token,
        Ok(Box::new(|| panic!("discarded installer ran"))),
    ));
    assert_eq!(ui.get_selected(), -1);
    assert!(has("install-update"));
    click("discard-update");
    click("install-update");
    assert!(has("download-update"));

    let count = Arc::new(AtomicUsize::new(0));
    for success in [false, true] {
        click("download-update");
        let calls = count.clone();
        let token = ctl.active_download();
        ui.invoke_action("category".into(), "1".into());
        send(Downloaded(
            token,
            Ok(Box::new(move || {
                calls.fetch_add(1, Ordering::SeqCst);
                if success {
                    Ok(false)
                } else {
                    Err("无法打开安装向导".into())
                }
            })),
        ));
        assert_eq!(ui.get_category(), 1);
        click("install-update");
        assert_eq!(count.load(Ordering::SeqCst), success as usize);
        ui.invoke_action("category".into(), "0".into());
        assert!(row("install-update").value.contains("v1.0.1"));
        if !success {
            // A real write failure in this isolated profile must gate both
            // handoff paths. Retain the verified package for a later retry.
            let obstruction = root.join("quick-restore.json");
            fs::create_dir(&obstruction).unwrap();
            click("quick-restore");
            click("install-update");
            assert!(has("retry-save") && has("install-update"));
            assert!(ui.get_notice().contains("尚未保存"));
            assert_eq!(count.load(Ordering::SeqCst), 0);
            fs::remove_dir(obstruction).unwrap();
            click("quick-restore");
        }
        select("install-update");
        press(ui, Key::Return);
        click("install-update");
        assert_eq!(count.load(Ordering::SeqCst), 1 + success as usize);
        assert!(!has("retry-save"));
        if success {
            assert_eq!(row("check-update").value, "已启动更新程序");
        } else {
            assert_eq!(row("download-update").value, "无法打开安装向导");
        }
    }
    ctl.simulate_updates(false);
    press(ui, Key::Escape);
    assert!(ui.get_collapsed() && ui.get_query().is_empty());
}
