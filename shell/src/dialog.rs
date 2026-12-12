use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake as TaskWake, Waker};

use winit::event_loop::EventLoopProxy;
use winit::window::WindowId;

use crate::Wake;

#[derive(Debug, Clone)]
pub enum Asked {
    Open,
    OpenFolder,
    SaveAs(WindowId),
    Print(WindowId, Arc<Vec<u8>>),
    AutoSaveDir,
}

type Picked = Pin<Box<dyn Future<Output = Option<PathBuf>>>>;

pub struct Dialogs {
    pending: Vec<(Asked, Picked)>,
    waker: Waker,
}

struct ProxyWake(Mutex<EventLoopProxy<Wake>>);

impl TaskWake for ProxyWake {
    fn wake(self: Arc<Self>) {
        if let Ok(proxy) = self.0.lock() {
            let _ = proxy.send_event(Wake::Dialog);
        }
    }
}

impl Dialogs {
    pub fn new(proxy: EventLoopProxy<Wake>) -> Dialogs {
        Dialogs { pending: Vec::new(), waker: Waker::from(Arc::new(ProxyWake(Mutex::new(proxy)))) }
    }

    pub fn ask(&mut self, asked: Asked, picked: impl Future<Output = Option<rfd::FileHandle>> + 'static) {
        let picked = async move { picked.await.map(|handle| handle.path().to_path_buf()) };
        self.pending.push((asked, Box::pin(picked)));
        self.waker.wake_by_ref();
    }

    pub fn answered(&mut self) -> Vec<(Asked, Option<PathBuf>)> {
        let mut context = Context::from_waker(&self.waker);
        let mut answered = Vec::new();
        let mut waiting = Vec::new();
        for (asked, mut picked) in self.pending.drain(..) {
            match picked.as_mut().poll(&mut context) {
                Poll::Ready(path) => answered.push((asked, path)),
                Poll::Pending => waiting.push((asked, picked)),
            }
        }
        self.pending = waiting;
        answered
    }
}
