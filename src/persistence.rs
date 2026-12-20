//! One ordered disk writer. Each destination keeps only its most recent pending snapshot.
use omapdf::state::{Library, merge_library};
use parking_lot::Mutex;
use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, LazyLock, mpsc},
};

type Job = Box<dyn FnOnce() + Send>;
static WRITER: LazyLock<mpsc::Sender<Job>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("library-writer".into())
        .spawn(move || {
            for job in rx {
                job()
            }
        })
        .expect("Cannot start library writer");
    tx
});

pub fn flush() {
    let (tx, rx) = mpsc::channel();
    WRITER
        .send(Box::new(move || {
            let _ = tx.send(());
        }))
        .expect("Library writer stopped");
    rx.recv().expect("Library writer stopped");
}

#[derive(Default)]
pub struct Pending<T>(Arc<Mutex<Option<T>>>);
impl<T: Send + 'static> Pending<T> {
    pub fn submit(&self, value: T, write: impl FnOnce(T) + Send + 'static) {
        let pending = self.0.clone();
        if pending.lock().replace(value).is_some() {
            return;
        }
        WRITER
            .send(Box::new(move || {
                let value = pending.lock().take().unwrap();
                write(value);
            }))
            .expect("Library writer stopped");
    }
}

pub struct SharedLibrary {
    current: RefCell<Arc<Library>>,
    baseline: Arc<Mutex<Arc<Library>>>,
    pending: Pending<Arc<Library>>,
    pub revision: Cell<u64>,
    pub error: Arc<Mutex<Option<String>>>,
}
pub type LibraryHandle = Rc<SharedLibrary>;
impl SharedLibrary {
    pub fn new(library: Library) -> LibraryHandle {
        let current = Arc::new(library);
        Rc::new(Self {
            current: RefCell::new(current.clone()),
            baseline: Arc::new(Mutex::new(current)),
            pending: Default::default(),
            revision: Default::default(),
            error: Default::default(),
        })
    }
    pub fn read(&self) -> Ref<'_, Library> {
        Ref::map(self.current.borrow(), Arc::as_ref)
    }
    pub fn document_path(&self, id: &str) -> Option<PathBuf> {
        self.read().documents.get(id).map(|doc| doc.path.clone())
    }
    pub fn snapshot(&self) -> Arc<Library> {
        self.current.borrow().clone()
    }
    pub fn position_update(&self) -> RefMut<'_, Library> {
        RefMut::map(self.current.borrow_mut(), Arc::make_mut)
    }
    pub fn write(&self) -> RefMut<'_, Library> {
        self.revision.set(self.revision.get().wrapping_add(1));
        RefMut::map(self.current.borrow_mut(), Arc::make_mut)
    }
    pub fn save(&self, path: PathBuf) {
        let baseline = self.baseline.clone();
        let errors = self.error.clone();
        self.pending
            .submit(self.current.borrow().clone(), move |edited| {
                let result = (|| -> anyhow::Result<()> {
                    let mut base = baseline.lock();
                    let latest = Library::load(&path)?;
                    let mut merged = merge_library(&base, &edited, latest);
                    merged.normalize_ids();
                    merged.prune_deleted();
                    merged.save(&path)?;
                    // Keep the common path uniquely owned on the UI thread. The
                    // writer already owns this snapshot after a conflict-free save.
                    *base = if merged == *edited {
                        Arc::new(merged)
                    } else {
                        edited
                    };
                    Ok(())
                })();
                if let Err(error) = result {
                    log::error!("Cannot save library: {error:#}");
                    *errors.lock() = Some(format!("Cannot save library: {error:#}"));
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_during_a_write_coalesce_without_overtaking_it() {
        let (started, wait) = mpsc::channel();
        let (resume, blocked) = mpsc::channel();
        let writes = Arc::new(Mutex::new(Vec::new()));
        let pending = Pending::default();
        let first = writes.clone();
        pending.submit(1, move |i| {
            started.send(()).unwrap();
            blocked.recv().unwrap();
            first.lock().push(i);
        });
        wait.recv().unwrap();
        for i in 2..=10 {
            let output = writes.clone();
            pending.submit(i, move |i| output.lock().push(i));
        }
        resume.send(()).unwrap();
        flush();
        assert_eq!(&*writes.lock(), &[1, 10]);
    }
}
