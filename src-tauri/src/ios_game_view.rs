//! Full-screen in-app game browser for iOS/iPadOS.
//!
//! Game pages cannot be framed inside the store webview (X-Frame-Options, CSP
//! frame-ancestors, and WebKit has no way to opt out of either), and WKWebView
//! ignores nothing there, so a game opens in its own top-level WKWebView
//! layered over the store instead of an iframe. It fills the whole screen with
//! no store chrome, pinch zoom is disabled, and a small floating button brings
//! the store back.

use std::sync::Mutex;

use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{define_class, extern_class, extern_methods, msg_send, sel, MainThreadOnly};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{MainThreadMarker, NSString, NSURL, NSURLRequest};
use objc2_ui_kit::{
    UIApplication, UIButton, UIButtonType, UIColor, UIControlEvents, UIControlState, UIResponder,
    UIScrollView, UIView, UIViewAutoresizing,
};
use objc2_web_kit::WKWebViewConfiguration;

// `objc2-web-kit` only exports WKWebView on macOS; declare the iOS framework
// class here (the same way wry does for its own iOS webview).
extern_class!(
    #[unsafe(super(UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[derive(Debug, PartialEq, Eq, Hash)]
    struct WKWebView;
);

unsafe impl NSObjectProtocol for WKWebView {}

#[allow(non_snake_case)]
impl WKWebView {
    extern_methods!(
        #[unsafe(method(initWithFrame:configuration:))]
        unsafe fn initWithFrame_configuration(
            this: Allocated<Self>,
            frame: CGRect,
            configuration: &WKWebViewConfiguration,
        ) -> Retained<Self>;

        #[unsafe(method(loadRequest:))]
        unsafe fn load_request(&self, request: &NSURLRequest) -> Option<Retained<AnyObject>>;
    );
}

struct OpenGame {
    /// `Retained<WKWebView>` pointer kept alive until the view is closed.
    webview: usize,
    /// `Retained<UIButton>` pointer for the floating back button.
    button: usize,
    /// `Retained<CloseTarget>` pointer (UIKit does not retain button targets).
    target: usize,
}

static OPEN_GAME: Mutex<Option<OpenGame>> = Mutex::new(None);

pub struct CloseTargetIvars;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = CloseTargetIvars]
    struct CloseTarget;

    unsafe impl NSObjectProtocol for CloseTarget {}

    impl CloseTarget {
        #[unsafe(method(closeTapped))]
        fn close_tapped(&self) {
            close();
        }
    }
);

impl CloseTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let target = mtm.alloc::<CloseTarget>().set_ivars(CloseTargetIvars);
        unsafe { msg_send![super(target), init] }
    }
}

/// Removes the game webview and its back button, returning to the store.
pub fn close() {
    let entry = match OPEN_GAME.lock() {
        Ok(mut guard) => guard.take(),
        Err(_) => None,
    };
    let Some(entry) = entry else { return };
    unsafe {
        if let Some(webview) = Retained::<WKWebView>::from_raw(entry.webview as *mut WKWebView) {
            webview.removeFromSuperview();
        }
        if let Some(button) = Retained::<UIButton>::from_raw(entry.button as *mut UIButton) {
            button.removeFromSuperview();
        }
        // Drop the last reference to the button target after the button is gone.
        drop(Retained::<CloseTarget>::from_raw(
            entry.target as *mut CloseTarget,
        ));
    }
}

/// Opens `url` in a full-screen WKWebView over the store. Must run on the main thread.
pub fn open(url: &str) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("the game view must be created on the main thread")?;
    close();

    let Some(ns_url) = NSURL::URLWithString(&NSString::from_str(url)) else {
        return Err("The game URL is invalid.".to_string());
    };

    autoreleasepool(|_pool| {
        let Some(window) = (UIApplication::sharedApplication(mtm).keyWindow()) else {
            return Err("The app window is not available.".to_string());
        };
        let Some(root) = window.rootViewController() else {
            return Err("The app window has no root view controller.".to_string());
        };
        let Some(view) = root.view() else {
            return Err("The app window has no view.".to_string());
        };

        let webview = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            let webview = WKWebView::initWithFrame_configuration(
                mtm.alloc::<WKWebView>(),
                view.bounds(),
                &config,
            );
            webview.setAutoresizingMask(
                UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight,
            );
            webview.setBackgroundColor(Some(&UIColor::whiteColor()));

            // Games usually have no viewport meta tag, so WebKit would leave
            // pinch-to-zoom on. Turn the gesture off for the game webview.
            let scroll_view: Retained<UIScrollView> = msg_send![&*webview, scrollView];
            if let Some(pinch) = scroll_view.pinchGestureRecognizer() {
                pinch.setEnabled(false);
            }
            scroll_view.setBouncesZoom(false);

            webview.load_request(&NSURLRequest::requestWithURL(&ns_url));
            view.addSubview(&webview);
            webview
        };

        let target = CloseTarget::new(mtm);
        let button = UIButton::buttonWithType(UIButtonType::System, mtm);
        button.setTitle_forState(Some(&NSString::from_str("✕")), UIControlState::Normal);
        button.setTitleColor_forState(Some(&UIColor::whiteColor()), UIControlState::Normal);
        button.setBackgroundColor(Some(&UIColor::colorWithWhite_alpha(0.0, 0.45)));
        let insets = view.safeAreaInsets();
        button.setFrame(CGRect::new(
            CGPoint::new(insets.left + 10.0, insets.top + 10.0),
            CGSize::new(44.0, 44.0),
        ));
        unsafe {
            let target_obj: &AnyObject = &target;
            button.addTarget_action_forControlEvents(
                Some(target_obj),
                sel!(closeTapped),
                UIControlEvents::TouchUpInside,
            );
        }
        view.addSubview(&button);

        if let Ok(mut guard) = OPEN_GAME.lock() {
            *guard = Some(OpenGame {
                webview: Retained::into_raw(webview) as usize,
                button: Retained::into_raw(button) as usize,
                target: Retained::into_raw(target) as usize,
            });
        }
        Ok(())
    })
}
