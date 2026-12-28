use eframe::egui;
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

// Drop obsolete results immediately and coalesce rapid selections. A running
// decoder cannot always be cancelled, so never overlap it with its replacement.
pub(crate) struct Latest<T> {
    running: Option<thread::JoinHandle<()>>,
    rx: Option<Receiver<T>>,
    pending: Option<Box<dyn FnOnce() -> T + Send>>,
}
impl<T> Default for Latest<T> {
    fn default() -> Self {
        Self {
            running: None,
            rx: None,
            pending: None,
        }
    }
}
impl<T: Send + 'static> Latest<T> {
    pub(crate) fn clear(&mut self) {
        self.rx = None;
        self.pending = None;
    }
    pub(crate) fn request(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce() -> T + Send + 'static,
    ) {
        self.rx = None;
        self.pending = Some(Box::new(work));
        self.pump(ctx);
    }
    fn pump(&mut self, ctx: &egui::Context) {
        if self.running.as_ref().is_some_and(|job| !job.is_finished()) {
            return;
        }
        if let Some(job) = self.running.take() {
            let _ = job.join();
        }
        if let Some(work) = self.pending.take() {
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            self.rx = Some(rx);
            self.running = Some(thread::spawn(move || {
                let _ = tx.send(work());
                ctx.request_repaint();
            }));
        }
    }
    pub(crate) fn busy(&self) -> bool {
        self.rx.is_some() || self.pending.is_some()
    }
    pub(crate) fn take_ready(&mut self, ctx: &egui::Context) -> Option<Result<T, TryRecvError>> {
        self.pump(ctx);
        let result = self.rx.as_ref()?.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            return None;
        }
        self.rx = None;
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn rapid_replacements_do_not_start_obsolete_decodes() {
        let ctx = egui::Context::default();
        let (release, block) = mpsc::channel();
        let mut worker = Latest::default();
        worker.request(&ctx, move || {
            block.recv_timeout(Duration::from_secs(3)).unwrap();
            1
        });
        worker.request(&ctx, || -> i32 { panic!("obsolete request ran") });
        worker.clear();
        worker.request(&ctx, || -> i32 {
            panic!("obsolete request ran after reset")
        });
        worker.request(&ctx, || 99);
        assert!(worker.rx.is_none());
        assert!(worker.pending.is_some());
        release.send(()).unwrap();
        let limit = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = worker.take_ready(&ctx) {
                assert_eq!(result.unwrap(), 99);
                break;
            }
            assert!(std::time::Instant::now() < limit);
            thread::sleep(Duration::from_millis(1));
        }
        assert!(!worker.busy());
    }
}
