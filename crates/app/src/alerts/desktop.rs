use std::path::Path;

use async_channel::Sender;
use gpui_kit::SystemNotification;

#[cfg(target_os = "linux")]
pub async fn show(
    alert: &SystemNotification,
    path: &Path,
    clicked: Sender<()>,
) -> anyhow::Result<()> {
    let path = path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("Invalid icon path"))?;
    let handle = notify_rust::Notification::new()
        .appname("Peepochat")
        .summary(&alert.title)
        .body(&alert.body)
        .icon(path)
        .hint(notify_rust::Hint::SuppressSound(true))
        .action("default", "Open")
        .show_async()
        .await?;
    handle
        .wait_for_action_async(|response| {
            if matches!(response, notify_rust::NotificationResponse::Default) {
                let _ = clicked.try_send(());
            }
        })
        .await;
    Ok(())
}

#[cfg(target_os = "windows")]
pub async fn show(
    alert: &SystemNotification,
    path: &Path,
    clicked: Sender<()>,
) -> anyhow::Result<()> {
    use tauri_winrt_notification::{IconCrop, Toast};
    const ID: &str = "lol.rcw.peepochat";
    windows_registry::CURRENT_USER
        .create(format!(r"Software\Classes\AppUserModelId\{ID}"))?
        .set_string("DisplayName", "Peepochat")?;
    Toast::new(ID)
        .title(&alert.title)
        .text1(&alert.body)
        .icon(path, IconCrop::Circular, "Profile picture")
        .sound(None)
        .on_activated(move |_| {
            let _ = clicked.try_send(());
            Ok(())
        })
        .show()?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub async fn show(alert: &SystemNotification, path: &Path, _: Sender<()>) -> anyhow::Result<()> {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSArray, NSBundle, NSError, NSString, NSURL};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationAttachment,
        UNNotificationRequest, UNUserNotificationCenter,
    };

    anyhow::ensure!(
        NSBundle::mainBundle().bundleIdentifier().is_some(),
        "App bundle required"
    );
    let (tx, rx) = async_channel::bounded(1);
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert,
            &RcBlock::new(move |granted: Bool, _: *mut NSError| {
                let _ = tx.try_send(granted.as_bool());
            }),
        );
    if !rx.recv().await? {
        return Ok(());
    }
    let (tx, rx) = async_channel::bounded(1);
    {
        let url =
            NSURL::from_file_path(path).ok_or_else(|| anyhow::anyhow!("Invalid icon path"))?;
        let attachment = unsafe {
            UNNotificationAttachment::attachmentWithIdentifier_URL_options_error(
                &NSString::from_str("avatar"),
                &url,
                None,
            )
        }
        .map_err(|error| anyhow::anyhow!("{}", error.localizedDescription()))?;
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&alert.title));
        content.setBody(&NSString::from_str(&alert.body));
        content.setAttachments(&NSArray::from_retained_slice(&[attachment]));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&alert.tag),
            &content,
            None,
        );
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(
                &request,
                Some(&RcBlock::new(move |error: *mut NSError| {
                    let _ = tx.try_send(error.is_null());
                })),
            );
    }
    anyhow::ensure!(rx.recv().await?, "Could not post notification");
    Ok(())
}
