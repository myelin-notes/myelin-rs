use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_foundation::NSPoint;
use objc2_ui_kit::{UIScrollView, UIView};
use std::cell::RefCell;
use wry::{WebView, WebViewExtIOS};

define_class!(
    #[unsafe(super(UIView))]
    #[name = "MyelinOutputHost"]
    #[ivars = RefCell<Vec<[i32; 4]>>]
    pub(super) struct Host;

    impl Host {
        #[unsafe(method(pointInside:withEvent:))]
        fn inside(&self, point: NSPoint, event: *mut objc2::runtime::AnyObject) -> bool {
            let regions = self.ivars().borrow();
            if regions.is_empty() {
                return unsafe {msg_send![super(self), pointInside: point, withEvent: event]};
            }
            regions.iter().any(|&[x,y,w,h]| point.x >= x as f64 && point.x < (x+w) as f64 && point.y >= y as f64 && point.y < (y+h) as f64)
        }
    }
);

impl Host {
    pub(super) fn attach(web: &WebView) -> Option<Retained<Self>> {
        let view = web.webview();
        let parent = view.superview()?;
        let host = Self::alloc(view.mtm()).set_ivars(RefCell::default());
        let host: Retained<Self> =
            unsafe { msg_send![super(host), initWithFrame: view.frame()] };
        host.setHidden(true);
        host.setClipsToBounds(true);
        parent.addSubview(&host);
        host.addSubview(&view);
        let scroll: Retained<UIScrollView> = unsafe { msg_send![&*view, scrollView] };
        scroll.setScrollEnabled(false);
        Some(host)
    }

    pub(super) fn position(&self, web: &WebView, [x, y, w, h]: [i32; 4]) {
        let mut rect = self.frame();
        rect.origin.x = x.into();
        rect.origin.y = y.into();
        rect.size.width = w.into();
        rect.size.height = h.into();
        self.setFrame(rect);
        web.webview().setFrame(self.bounds());
    }
    pub(super) fn mask(&self, visible: &[[i32; 4]]) {
        self.ivars().replace(visible.to_vec());
        let layer = self.layer();
        super::native::mask_layer(&layer, visible);
    }
}
