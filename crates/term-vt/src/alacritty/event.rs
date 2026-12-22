//! Bounded terminal-side event collection for the Alacritty migration backend.
use alacritty_terminal::event::{Event, EventListener};

const MAX_EVENTS: usize = 256;
const MAX_EVENT_TEXT: usize = 64 * 1024;

/// Send-safe per-terminal event sink backed by a bounded async channel.
///
/// It can be cloned into a `Term` shared across threads.
#[derive(Clone)]
pub struct EventProxy(async_channel::Sender<Event>);

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        let size = match &event {
            Event::Title(s) | Event::PtyWrite(s) | Event::ClipboardStore(_, s) => s.len(),
            Event::ClipboardLoad(_, _) => return,
            _ => 0,
        };
        if size > MAX_EVENT_TEXT {
            return;
        }
        // Drop new events rather than blocking when the bounded queue is full.
        let _ = self.0.try_send(event);
    }
}

/// Creates a bounded send-safe event sink and the receiver a consumer drains.
pub fn event_channel() -> (EventProxy, async_channel::Receiver<Event>) {
    let (tx, rx) = async_channel::bounded(MAX_EVENTS);
    (EventProxy(tx), rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_is_send_and_bounds_events() {
        fn assert_send<T: Send + Sync>() {}
        assert_send::<EventProxy>();
        let (proxy, rx) = event_channel();
        use alacritty_terminal::event::EventListener;
        proxy.send_event(alacritty_terminal::event::Event::Bell);
        assert!(matches!(
            rx.try_recv(),
            Ok(alacritty_terminal::event::Event::Bell)
        ));
        // ClipboardLoad 被丢弃
        proxy.send_event(alacritty_terminal::event::Event::ClipboardLoad(
            alacritty_terminal::term::ClipboardType::Clipboard,
            std::sync::Arc::new(|s: &str| s.to_owned()),
        ));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn proxy_refuses_oversized_text_and_caps_the_queue() {
        let (proxy, rx) = event_channel();
        proxy.send_event(Event::Title("x".repeat(MAX_EVENT_TEXT + 1)));
        assert!(rx.try_recv().is_err());
        for _ in 0..MAX_EVENTS + 30 {
            proxy.send_event(Event::Bell);
        }
        let mut received = 0;
        while rx.try_recv().is_ok() {
            received += 1;
        }
        assert_eq!(received, MAX_EVENTS);
    }
}
