//! How a producer's failures reach its caller, and how the determinism harness
//! reports a producer it cannot exercise.

use std::cell::Cell;
use std::error::Error as _;

use aethyme_graph_storage::{
    FragmentStore, OverlayBuildError, OverlayFragment, StoreLookupError, StoreOpenError,
    bootstrap_repo,
};
use aethyme_producers::{
    OverlayProducer, ProducerCtx, ProducerError, assert_overlay_producer_is_deterministic,
};

fn store() -> (tempfile::TempDir, FragmentStore) {
    let temp = tempfile::tempdir().unwrap();
    bootstrap_repo(temp.path(), "test").unwrap();
    let store = FragmentStore::open(temp.path()).unwrap();
    (temp, store)
}

#[test]
fn a_context_without_a_repo_view_names_the_wiring_mistake() {
    let (_temp, store) = store();
    let error = ProducerCtx::new(&store).repo_view().err().unwrap();
    assert_eq!(
        error.to_string(),
        "producer failed: ProducerCtx built without a RepoView — structure-class producers \
         require with_repo()"
    );
    assert!(error.source().is_none());
}

#[test]
fn storage_and_build_failures_keep_their_cause() {
    let lookup = StoreLookupError::Open(StoreOpenError::Io {
        path: "/x".into(),
        message: "m".into(),
    });
    let error = ProducerError::from(lookup);
    assert_eq!(
        error.to_string(),
        "producer storage read failed: store lookup: FragmentStore: I/O at \"/x\": m"
    );
    assert_eq!(
        error.source().unwrap().to_string(),
        "store lookup: FragmentStore: I/O at \"/x\": m"
    );
    let error = ProducerError::from(OverlayBuildError::EmptyProducerVersion);
    assert_eq!(
        error.to_string(),
        "producer overlay construction failed: OverlayFragment: producer_version must not be empty"
    );
    assert!(
        error
            .source()
            .unwrap()
            .to_string()
            .contains("producer_version")
    );
}

/// A payload that either cannot be encoded or encodes as a number.
#[derive(Clone, PartialEq, serde::Deserialize)]
struct Payload(bool);

impl serde::Serialize for Payload {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0 {
            serializer.serialize_bool(true)
        } else {
            Err(serde::ser::Error::custom("unencodable"))
        }
    }
}

/// Fails or misencodes on one chosen call.
struct Scripted {
    calls: Cell<u8>,
    fail_on: u8,
    unencodable_on: u8,
}

impl OverlayProducer for Scripted {
    type Payload = Payload;

    fn kind(&self) -> &'static str {
        "scripted"
    }

    fn producer_version(&self) -> &'static str {
        "scripted/1"
    }

    fn produce(&self, _: &ProducerCtx<'_>) -> Result<OverlayFragment<Payload>, ProducerError> {
        self.calls.set(self.calls.get() + 1);
        if self.calls.get() == self.fail_on {
            return Err(ProducerError::Other("boom".into()));
        }
        let payload = Payload(self.calls.get() != self.unencodable_on);
        Ok(OverlayFragment::new(
            self.kind(),
            self.producer_version(),
            payload,
        )?)
    }
}

fn run(fail_on: u8, unencodable_on: u8) {
    let (_temp, store) = store();
    let producer = Scripted {
        calls: Cell::new(0),
        fail_on,
        unencodable_on,
    };
    assert_overlay_producer_is_deterministic(&producer, &ProducerCtx::new(&store));
}

#[test]
#[should_panic(expected = "first produce() call failed: producer failed: boom")]
fn harness_reports_a_first_call_failure() {
    run(1, 0);
}

#[test]
#[should_panic(expected = "second produce() call failed: producer failed: boom")]
fn harness_reports_a_second_call_failure() {
    run(2, 0);
}

#[test]
#[should_panic(expected = "first overlay failed to encode")]
fn harness_reports_a_first_overlay_it_cannot_encode() {
    run(0, 1);
}

#[test]
#[should_panic(expected = "second overlay failed to encode")]
fn harness_reports_a_second_overlay_it_cannot_encode() {
    run(0, 2);
}
