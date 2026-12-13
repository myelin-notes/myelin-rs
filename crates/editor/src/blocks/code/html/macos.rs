use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::NSView;
use objc2_foundation::NSPoint;
use std::cell::RefCell;
use wry::{WebView, WebViewExtMacOS};

define_class!(
    #[unsafe(super(NSView))]
    #[name = "MyelinOutputHost"]
    #[ivars = RefCell<Vec<[i32; 4]>>]
    pub(super) struct Host;

    impl Host {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            self.hit_child(point)
        }
    }
);

impl Host {
    fn hit_child(&self, point: NSPoint) -> Option<Retained<NSView>> {
        let parent = unsafe { self.superview() }?;
        let p = self.convertPoint_fromView(point, Some(&parent));
        let regions = self.ivars().borrow();
        if !regions.is_empty()
            && !regions.iter().any(|&[x, y, w, h]| {
                p.x >= x as f64 && p.x < (x + w) as f64 && p.y >= y as f64 && p.y < (y + h) as f64
            })
        {
            return None;
        }
        drop(regions);
        unsafe { msg_send![super(self), hitTest: point] }
    }

    pub(super) fn attach(web: &WebView) -> Option<Retained<Self>> {
        let view = web.webview();
        let parent = unsafe { view.superview() }?;
        let host = Self::alloc(view.mtm()).set_ivars(RefCell::default());
        let host: Retained<Self> = unsafe { msg_send![super(host), initWithFrame: view.frame()] };
        host.setHidden(true);
        host.setWantsLayer(true);
        parent.replaceSubview_with(&view, &host);
        host.addSubview(&view);
        view.setFrame(host.bounds());
        Some(host)
    }

    pub(super) fn position(&self, web: &WebView, [x, y, w, h]: [i32; 4]) {
        let Some(parent) = (unsafe { self.superview() }) else {
            return;
        };
        let mut rect = parent.bounds();
        rect.origin.x += f64::from(x);
        rect.origin.y += if parent.isFlipped() {
            f64::from(y)
        } else {
            rect.size.height - f64::from(y + h)
        };
        rect.size.width = f64::from(w);
        rect.size.height = f64::from(h);
        self.setFrame(rect);
        web.webview().setFrame(self.bounds());
    }

    pub(super) fn mask(&self, visible: &[[i32; 4]]) {
        use objc2_core_graphics::CGMutablePath;
        use objc2_quartz_core::CAShapeLayer;
        self.ivars().replace(visible.to_vec());
        let Some(layer) = self.layer() else { return };
        if visible.is_empty() {
            unsafe { layer.setMask(None) };
            return;
        }
        let bounds = layer.bounds();
        let path = CGMutablePath::new();
        for &[x, y, w, h] in visible {
            let mut rect = bounds;
            rect.origin.x = x.into();
            rect.origin.y = y.into();
            rect.size.width = w.into();
            rect.size.height = h.into();
            unsafe { CGMutablePath::add_rect(Some(&path), std::ptr::null(), rect) };
        }
        let mask = CAShapeLayer::new();
        mask.setFrame(bounds);
        mask.setPath(Some(&path));
        // Only an unparented layer can be used as a mask.
        unsafe { layer.setMask(Some(&mask)) };
    }
}
