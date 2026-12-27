//! One subscriber's wake mailbox, and the subscription that waits on it and deregisters on drop.

use super::*;

/// What the reader of a subscription said since the writer last looked ([`PublisherSubscription::wait_shaped`]).
#[derive(Debug, Default)]
pub(crate) struct ReaderWords {
    /// It read the frame on its way (`Request::FrameRead`).
    pub(crate) read: bool,
    /// It missed a patch and asks for a whole frame (`Request::ObserveResync`).
    pub(crate) resync: bool,
    /// The bar series it shows now (`Request::ObserveSeries`; the inner `None` is every series).
    pub(crate) series: Option<Option<Vec<vike_tradehub_client::proto::SeriesKeyWire>>>,
}

impl ReaderWords {
    fn is_empty(&self) -> bool {
        !self.read && !self.resync && self.series.is_none()
    }
}

pub(super) struct MailboxInner {
    /// A publish was pushed since the writer last looked.
    pushed: bool,
    closed: bool,
    /// The subscription's reader's words, until its writer looks ([`PublisherMailbox::wait_shaped`]).
    words: ReaderWords,
}

impl PublisherMailbox {
    pub(super) fn new(cap: usize) -> Arc<Self> {
        Arc::new(PublisherMailbox {
            inner: Mutex::new(MailboxInner {
                pushed: false,
                closed: false,
                words: ReaderWords::default(),
            }),
            cv: Condvar::new(),
            cap,
        })
    }

    /// Producer side (the publisher thread): note a publish and wake the writer. NEVER blocks and never fails — a
    /// closed mailbox silently ignores the push (the subscriber is gone). This is the property that keeps one slow
    /// client from ever stalling the publisher.
    pub(super) fn push(&self) {
        let mut g = self.inner.lock().expect("mailbox poisoned");
        if g.closed || self.cap == 0 {
            return;
        }
        g.pushed = true;
        drop(g);
        self.cv.notify_one();
    }

    /// The writer's wait: until a push, a word of its reader, the close or `timeout`, whichever is first. The writer
    /// builds its frame from the publisher's newest ([`PublisherHandle::latest_frame`]), so a publish it slept through
    /// is one it never needed.
    pub(super) fn wait_shaped(&self, timeout: Duration) -> ShapedWake {
        let mut g = self.inner.lock().expect("mailbox poisoned");
        if !g.pushed && g.words.is_empty() && !g.closed {
            g = self.cv.wait_timeout(g, timeout).expect("mailbox poisoned").0;
        }
        if g.closed {
            return ShapedWake::Closed;
        }
        let framed = std::mem::take(&mut g.pushed);
        ShapedWake::Woke { framed, words: std::mem::take(&mut g.words) }
    }

    /// The subscription's reader said something: note it and wake the writer.
    fn say(&self, word: impl FnOnce(&mut ReaderWords)) {
        let mut g = self.inner.lock().expect("mailbox poisoned");
        word(&mut g.words);
        drop(g);
        self.cv.notify_one();
    }

    /// Close the mailbox: no more pushes accepted, a waiting writer wakes to [`ShapedWake::Closed`].
    pub(super) fn close(&self) {
        let mut g = self.inner.lock().expect("mailbox poisoned");
        g.closed = true;
        drop(g);
        self.cv.notify_all();
    }

    pub(super) fn is_closed(&self) -> bool {
        self.inner.lock().expect("mailbox poisoned").closed
    }
}

impl PublisherSubscription {
    /// The writer waits here (`crate::server::observer_push`).
    pub(crate) fn wait_shaped(&self, timeout: Duration) -> ShapedWake {
        self.mailbox.wait_shaped(timeout)
    }

    /// Where the subscription's reader's words land, for its writer's [`Self::wait_shaped`].
    pub(crate) fn reader_words(&self) -> PublisherReaderWords {
        PublisherReaderWords(Arc::clone(&self.mailbox))
    }
}

/// Where a subscription's reader says what it said ([`PublisherSubscription::reader_words`]).
pub(crate) struct PublisherReaderWords(Arc<PublisherMailbox>);

impl PublisherReaderWords {
    /// Note `word` and wake the writer.
    pub(crate) fn say(&self, word: impl FnOnce(&mut ReaderWords)) {
        self.0.say(word);
    }
}

impl Drop for PublisherSubscription {
    fn drop(&mut self) {
        self.mailbox.close();
        let mut g = self.shared.reg.lock().expect("registry poisoned");
        g.subs.retain(|s| s.id != self.id);
    }
}
