//! One background decoding thread with a small look-ahead cache.
//! The requested file always goes first; neighbours are decoded when idle.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

/// A path plus the stamp that tells whether a cached result is still current.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Key {
    pub path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
}

impl Key {
    pub fn of(path: &Path) -> Self {
        let meta = std::fs::metadata(path).ok();
        Self {
            path: path.to_path_buf(),
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
            len: meta.map_or(0, |m| m.len()),
        }
    }
}

struct State<T> {
    wanted: Option<Key>,
    ready: Option<(Key, T)>,
    /// Neighbours to keep decoded, most likely first.
    ahead: Vec<Key>,
    /// Neighbours already attempted (including failures and oversized ones).
    tried: Vec<Key>,
    cache: Vec<(Key, T)>,
    in_flight: Option<Key>,
    /// Bumped by `clear`, so a decode that was running then is thrown away.
    epoch: u64,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    work: Condvar,
    done: Condvar,
}

impl<T> Shared<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Loader<T> {
    shared: Arc<Shared<T>>,
}

impl<T: Send + 'static> Loader<T> {
    /// `notify` runs on the worker when a requested file is ready.
    /// `cacheable` limits what look-ahead may keep in memory.
    pub fn new(
        decode: impl Fn(&Path) -> T + Send + 'static,
        notify: impl Fn() + Send + 'static,
        cacheable: impl Fn(&T) -> bool + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                wanted: None,
                ready: None,
                ahead: Vec::new(),
                tried: Vec::new(),
                cache: Vec::new(),
                in_flight: None,
                epoch: 0,
            }),
            work: Condvar::new(),
            done: Condvar::new(),
        });
        let worker = shared.clone();
        std::thread::spawn(move || loop {
            let (key, epoch) = {
                let mut st = worker.lock();
                loop {
                    let next = st.wanted.clone().or_else(|| {
                        st.ahead
                            .iter()
                            .find(|k| {
                                !st.tried.contains(k) && !st.cache.iter().any(|(c, _)| c == *k)
                            })
                            .cloned()
                    });
                    if let Some(key) = next {
                        st.in_flight = Some(key.clone());
                        break (key, st.epoch);
                    }
                    st = worker.work.wait(st).unwrap_or_else(|e| e.into_inner());
                }
            };

            let result = decode(&key.path);

            let mut st = worker.lock();
            st.in_flight = None;
            if st.epoch != epoch {
                continue;
            }
            if st.wanted.as_ref() == Some(&key) {
                st.wanted = None;
                st.ready = Some((key, result));
                drop(st);
                worker.done.notify_all();
                notify();
            } else if st.ahead.contains(&key) {
                st.tried.push(key.clone());
                if cacheable(&result) {
                    st.cache.push((key, result));
                }
            }
        });
        Self { shared }
    }

    /// Ask for a file. Returns it at once if look-ahead already decoded it;
    /// otherwise it arrives later through `take`.
    pub fn request(&self, key: Key) -> Option<T> {
        let mut st = self.shared.lock();
        st.ready = None;
        // It is about to be on screen, so it no longer needs decoding ahead.
        st.ahead.retain(|k| *k != key);
        if let Some(i) = st.cache.iter().position(|(k, _)| *k == key) {
            st.wanted = None;
            return Some(st.cache.remove(i).1);
        }
        st.wanted = Some(key);
        self.shared.work.notify_one();
        None
    }

    /// The finished request, if any.
    pub fn take(&self) -> Option<(Key, T)> {
        self.shared.lock().ready.take()
    }

    /// Like `take`, but waits briefly so that small images appear without a flash.
    pub fn wait(&self, timeout: Duration) -> Option<(Key, T)> {
        let st = self.shared.lock();
        let (mut st, _) = self
            .shared
            .done
            .wait_timeout_while(st, timeout, |s| s.ready.is_none())
            .unwrap_or_else(|e| e.into_inner());
        st.ready.take()
    }

    /// Replace the look-ahead list and drop anything no longer on it.
    pub fn look_ahead(&self, keys: Vec<Key>) {
        let mut st = self.shared.lock();
        st.cache.retain(|(k, _)| keys.contains(k));
        st.tried.clear();
        st.ahead = keys;
        self.shared.work.notify_one();
    }

    /// Forget every request and free all decoded pixels.
    pub fn clear(&self) {
        let mut st = self.shared.lock();
        st.epoch += 1;
        st.wanted = None;
        st.ready = None;
        st.ahead = Vec::new();
        st.tried = Vec::new();
        st.cache = Vec::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATIENCE: Duration = Duration::from_secs(5);

    fn loader() -> (Loader<String>, Arc<Mutex<usize>>) {
        let count = Arc::new(Mutex::new(0));
        let seen = count.clone();
        let loader = Loader::new(
            move |path: &Path| {
                std::thread::sleep(Duration::from_millis(40));
                *seen.lock().unwrap() += 1;
                path.display().to_string()
            },
            || {},
            |result| !result.contains("big"),
        );
        (loader, count)
    }

    fn key(name: &str) -> Key {
        Key::of(Path::new(name))
    }

    #[test]
    fn neighbours_are_served_from_the_cache() {
        let (loader, count) = loader();
        loader.look_ahead(vec![key("b"), key("big")]);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(loader.request(key("b")), Some("b".into()));
        assert_eq!(loader.request(key("big")), None);
        assert_eq!(loader.wait(PATIENCE).unwrap().1, "big");
        assert_eq!(*count.lock().unwrap(), 3);
    }

    #[test]
    fn the_latest_request_wins() {
        let (loader, _) = loader();
        loader.request(key("x"));
        loader.request(key("y"));
        assert_eq!(loader.wait(PATIENCE).unwrap().1, "y");
    }

    #[test]
    fn clearing_discards_work_in_progress() {
        let (loader, _) = loader();
        loader.request(key("z"));
        loader.clear();
        assert!(loader.wait(Duration::from_millis(300)).is_none());
    }

    #[test]
    fn a_requested_neighbour_is_decoded_only_once() {
        let (loader, count) = loader();
        loader.look_ahead(vec![key("n")]);
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(loader.request(key("n")), None);
        assert_eq!(loader.wait(PATIENCE).unwrap().1, "n");
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(*count.lock().unwrap(), 1);
    }
}
