//! Tâche de fond avec progression et annulation ; l'interface ne bloque jamais.
use dirscope_core::Progress;
use eframe::egui;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Instant;

pub struct Job<T> {
    rx: Receiver<T>,
    pub progress: Arc<Progress>,
    pub started: Instant,
}

impl<T: Send + 'static> Job<T> {
    pub fn spawn(ctx: &egui::Context, f: impl FnOnce(&Progress) -> T + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let progress = Arc::new(Progress::default());
        let (p, ctx) = (progress.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = f(&p);
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        Self { rx, progress, started: Instant::now() }
    }

    /// `Some(Err(()))` : la tâche s'est arrêtée sur une erreur interne.
    pub fn poll(&self) -> Option<Result<T, ()>> {
        match self.rx.try_recv() {
            Ok(v) => Some(Ok(v)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(())),
        }
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Relaxed);
    }
}
