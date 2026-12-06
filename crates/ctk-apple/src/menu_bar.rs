use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags, NSMenu,
    NSMenuDelegate, NSMenuItem,
};
use objc2_foundation::{NSObjectProtocol, NSString};
use std::cell::RefCell;
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuKey {
    pub key: String,
    pub command: bool,
    pub shift: bool,
    pub option: bool,
    pub control: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuBarItem {
    pub label: String,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub key: Option<MenuKey>,
    pub action: Option<u64>,
    pub role: Option<crate::MenuRole>,
    pub sections: Vec<Vec<MenuBarItem>>,
}

pub trait MenuBarSource: Send + Sync + 'static {
    fn titles(&self) -> Vec<String>;
    fn sections(&self, menu: usize) -> Vec<Vec<MenuBarItem>>;
    fn activate(&self, action: u64);
    fn windows_menu(&self) -> Option<usize>;
}

pub(crate) struct MenuIvars {
    source: Arc<dyn MenuBarSource>,
    index: usize,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CtkAppleMenu"]
    #[ivars = MenuIvars]
    pub(crate) struct MenuController;

    impl MenuController {
        #[unsafe(method(activate:))]
        fn activate(&self, sender: &NSMenuItem) {
            self.ivars().source.activate(sender.tag() as u64);
        }
    }

    unsafe impl NSObjectProtocol for MenuController {}

    unsafe impl NSMenuDelegate for MenuController {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            menu.removeAllItems();
            populate(menu, &self.ivars().source.sections(self.ivars().index), self);
        }
    }
);

impl MenuController {
    fn new(mtm: MainThreadMarker, source: Arc<dyn MenuBarSource>, index: usize) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(MenuIvars { source, index });
        unsafe { msg_send![super(this), init] }
    }
}

fn modifiers(key: &MenuKey) -> NSEventModifierFlags {
    let mut flags = NSEventModifierFlags::empty();
    for (on, flag) in [
        (key.command, NSEventModifierFlags::Command),
        (key.shift, NSEventModifierFlags::Shift),
        (key.option, NSEventModifierFlags::Option),
        (key.control, NSEventModifierFlags::Control),
    ] {
        flags.set(flag, on);
    }
    flags
}

fn menu_item(item: &MenuBarItem, controller: &MenuController, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let key = NSString::from_str(item.key.as_ref().map_or("", |key| key.key.as_str()));
    let action = item.role.map(|role| Sel::register(role.action())).or(item.action.map(|_| sel!(activate:)));
    let native = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(&item.label), action, &key) };
    if let Some(key) = &item.key {
        native.setKeyEquivalentModifierMask(modifiers(key));
    }
    if let Some(action) = item.action {
        native.setTag(action as isize);
        unsafe { native.setTarget(Some(controller)) };
    }
    if let Some(checked) = item.checked {
        native.setState(if checked { NSControlStateValueOn } else { NSControlStateValueOff });
    }
    if !item.sections.is_empty() {
        let submenu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&item.label));
        populate(&submenu, &item.sections, controller);
        native.setSubmenu(Some(&submenu));
    }
    native.setEnabled(item.enabled && (action.is_some() || !item.sections.is_empty()));
    native
}

fn populate(menu: &NSMenu, sections: &[Vec<MenuBarItem>], controller: &MenuController) {
    let mtm = controller.mtm();
    menu.setAutoenablesItems(false);
    for section in sections.iter().filter(|section| !section.is_empty()) {
        if menu.numberOfItems() > 0 {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
        for item in section {
            menu.addItem(&menu_item(item, controller, mtm));
        }
    }
}

thread_local! {
    static CONTROLLERS: RefCell<Vec<Retained<MenuController>>> = const { RefCell::new(Vec::new()) };
}

pub fn install_menu_bar(source: Arc<dyn MenuBarSource>) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let bar = NSMenu::new(mtm);
        let app = NSApplication::sharedApplication(mtm);
        let windows = source.windows_menu();
        let controllers: Vec<_> = source.titles().into_iter().enumerate().map(|(index, title)| {
            let controller = MenuController::new(mtm, Arc::clone(&source), index);
            let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&title));
            menu.setDelegate(Some(ProtocolObject::from_ref(&*controller)));
            populate(&menu, &source.sections(index), &controller);
            if windows == Some(index) {
                app.setWindowsMenu(Some(&menu));
            }
            let item = NSMenuItem::new(mtm);
            item.setSubmenu(Some(&menu));
            bar.addItem(&item);
            controller
        }).collect();
        CONTROLLERS.with(|slot| *slot.borrow_mut() = controllers);
        app.setMainMenu(Some(&bar));
    });
}
