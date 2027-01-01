//! Notifications in the Notification Center. All of this is called on the main thread, but macOS answers on others.
use crate::notes::{Did, Note, Tell};
use block2::{DynBlock, RcBlock};
use objc2::{AnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject}};
use objc2_foundation::{NSArray, NSBundle, NSError, NSSet, NSString};
use objc2_user_notifications::*;
use std::{cell::RefCell, collections::HashMap};

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and this one has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Tell]
    struct Answers;

    unsafe impl NSObjectProtocol for Answers {}

    unsafe impl UNUserNotificationCenterDelegate for Answers {
        /// Also while the window of Titip is in front.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn present(&self, _: &UNUserNotificationCenter, _: &UNNotification, done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
            done.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn answered(&self, _: &UNUserNotificationCenter, r: &UNNotificationResponse, done: &DynBlock<dyn Fn()>) {
            let (key, action) = (r.notification().request().identifier().to_string(), r.actionIdentifier());
            // SAFETY: constants of the framework.
            let (open, dismiss) = unsafe { (UNNotificationDefaultActionIdentifier, UNNotificationDismissActionIdentifier) };
            let did = if &*action == open { Some(Did::Open) } else if &*action == dismiss { Some(Did::Dismiss) } else {
                let text = r.downcast_ref::<UNTextInputNotificationResponse>().map(|t| t.userText().to_string());
                action.to_string().parse().ok().map(|n| Did::Act(n, text))
            };
            if let Some(d) = did { self.ivars()(key, d) }
            done.call(());
        }
    }
);

struct Center {
    center: Retained<UNUserNotificationCenter>,
    _answers: Retained<Answers>, // the center does not keep it
    /// One for each set of buttons. They have to be known before a notification uses them.
    kinds: HashMap<String, Retained<UNNotificationCategory>>,
}

thread_local!(static CENTER: RefCell<Option<Center>> = const { RefCell::new(None) });

/// Without a bundle, as in the tests, macOS would end the program.
fn with(tell: Option<&Tell>, f: impl FnOnce(&mut Center)) {
    if NSBundle::mainBundle().bundleIdentifier().is_none() { return }
    CENTER.with_borrow_mut(|c| {
        if let (None, Some(tell)) = (&c, tell) {
            let center = UNUserNotificationCenter::currentNotificationCenter();
            let answers = Answers::alloc().set_ivars(tell.clone());
            // SAFETY: the usual `init` of NSObject.
            let answers: Retained<Answers> = unsafe { msg_send![super(answers), init] };
            center.setDelegate(Some(ProtocolObject::from_ref(&*answers)));
            *c = Some(Center { center, _answers: answers, kinds: HashMap::new() });
        }
        if let Some(c) = c { f(c) }
    });
}

/// Buttons of a notification that is still there from before a restart also need an answer.
pub fn start(tell: &Tell) { with(Some(tell), |_| {}) }

fn kind(n: &Note) -> (String, Retained<UNNotificationCategory>) {
    let id = serde_json::to_string(&n.actions).unwrap_or_default();
    let actions: Vec<Retained<UNNotificationAction>> = n.actions.iter().enumerate().map(|(i, a)| {
        let (i, name) = (NSString::from_str(&i.to_string()), NSString::from_str(&a.name));
        if a.reply {
            Retained::into_super(UNTextInputNotificationAction::actionWithIdentifier_title_options_textInputButtonTitle_textInputPlaceholder(
                &i, &name, UNNotificationActionOptions::empty(), &NSString::from_str("Send"), &NSString::from_str("Reply")))
        } else { UNNotificationAction::actionWithIdentifier_title_options(&i, &name, UNNotificationActionOptions::empty()) }
    }).collect();
    let c = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(&NSString::from_str(&id),
        &NSArray::from_retained_slice(&actions), &NSArray::new(), UNNotificationCategoryOptions::CustomDismissAction);
    (id, c)
}

pub fn show(key: &str, below: &str, n: &Note, tell: &Tell) {
    with(Some(tell), |c| {
        let (id, k) = kind(n);
        if !c.kinds.contains_key(&id) {
            if c.kinds.len() > 200 { c.kinds.clear() }
            c.kinds.insert(id.clone(), k);
            let all: Vec<_> = c.kinds.values().cloned().collect();
            c.center.setNotificationCategories(&NSSet::from_retained_slice(&all));
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&n.title));
        content.setSubtitle(&NSString::from_str(below));
        content.setBody(&NSString::from_str(&n.text));
        content.setCategoryIdentifier(&NSString::from_str(&id));
        content.setThreadIdentifier(&NSString::from_str(below));
        if n.quiet { content.setInterruptionLevel(UNNotificationInterruptionLevel::Passive) }
        else { content.setSound(Some(&UNNotificationSound::defaultSound())) }
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(key), &content, None);
        let (center, tell) = (c.center.clone(), tell.clone());
        // macOS asks the user the first time, and then answers at once.
        let allowed = RcBlock::new(move |ok: Bool, _: *mut NSError| {
            tell(String::new(), Did::Blocked(!ok.as_bool()));
            if ok.as_bool() { center.addNotificationRequest_withCompletionHandler(&request, None) }
        });
        c.center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &allowed);
    });
}

pub fn remove(key: &str) {
    with(None, |c| {
        let ids = NSArray::from_retained_slice(&[NSString::from_str(key)]);
        c.center.removeDeliveredNotificationsWithIdentifiers(&ids);
        c.center.removePendingNotificationRequestsWithIdentifiers(&ids);
    });
}

/// macOS keeps them while Titip is not running, so only those that are gone from the phone have to go.
pub fn restore(device: &str, _: Vec<(String, String, Note)>, keys: Vec<String>, tell: &Tell) {
    with(Some(tell), |c| {
        let (center, device) = (c.center.clone(), device.to_owned());
        c.center.getDeliveredNotificationsWithCompletionHandler(&RcBlock::new(move |all: std::ptr::NonNull<NSArray<UNNotification>>| {
            // SAFETY: macOS passes a valid list.
            let gone: Vec<_> = unsafe { all.as_ref() }.iter().map(|n| n.request().identifier())
                .filter(|k| { let k = k.to_string(); k.starts_with(&device) && !keys.contains(&k) }).collect();
            center.removeDeliveredNotificationsWithIdentifiers(&NSArray::from_retained_slice(&gone));
        }));
    });
}

pub fn check(tell: &Tell) {
    with(Some(tell), |c| {
        let tell = tell.clone();
        c.center.getNotificationSettingsWithCompletionHandler(&RcBlock::new(move |s: std::ptr::NonNull<UNNotificationSettings>| {
            // SAFETY: macOS passes valid settings.
            let status = unsafe { s.as_ref() }.authorizationStatus();
            tell(String::new(), Did::Blocked(status == UNAuthorizationStatus::Denied));
        }));
    });
}

pub fn open_settings() {
    let _ = std::process::Command::new("open").arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=id.titip.desktop").spawn();
}
