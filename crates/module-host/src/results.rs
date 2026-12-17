//! 결과 통로. 셸이 발급할 때 `(ModuleId, ActivationId)` 를 고정하고, 작업 스레드의 `post` 는
//! 큐에 넣은 뒤 메인 루프를 깨운다. 셸은 메인에서 큐를 비우며 활성화 ID 를 다시 확인한다.

use module_api::{
    ActivationId, ModuleError, ModuleId, RequestId, ResultSink, WorkOutcome, WorkResult,
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

type Waker = Box<dyn Fn() + Send + Sync>;

/// 메인 큐. 여러 활성화의 통로가 같은 큐를 쓴다.
#[derive(Clone)]
pub struct ResultQueue {
    inner: Arc<Mutex<VecDeque<WorkResult>>>,
    waker: Arc<Waker>,
}

impl ResultQueue {
    /// `waker` 는 작업 스레드에서 불린다: 메인 루프에 "큐를 비워라" 를 예약해야 한다.
    pub fn new(waker: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            inner: Arc::default(),
            waker: Arc::new(Box::new(waker)),
        }
    }

    /// 활성화 하나에 고정한 통로를 발급한다.
    pub fn sink(&self, module: ModuleId, activation: ActivationId) -> Arc<HostResultSink> {
        Arc::new(HostResultSink {
            module,
            activation,
            queue: self.clone(),
            closed: AtomicBool::new(false),
        })
    }

    /// 메인에서 쌓인 결과를 모두 꺼낸다.
    pub fn drain(&self) -> Vec<WorkResult> {
        self.inner
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }
}

/// 활성화 하나에 고정한 `ResultSink`.
pub struct HostResultSink {
    module: ModuleId,
    activation: ActivationId,
    queue: ResultQueue,
    closed: AtomicBool,
}

impl HostResultSink {
    /// 공통 정리의 첫 단계: 이후 결과는 버린다.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

impl ResultSink for HostResultSink {
    fn post(&self, request: RequestId, outcome: WorkOutcome) -> Result<(), ModuleError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err("결과 통로가 닫힘".to_string());
        }
        let result = WorkResult {
            module: self.module,
            activation: self.activation,
            request,
            outcome,
        };
        self.queue
            .inner
            .lock()
            .map_err(|_| "결과 큐 잠금 실패".to_string())?
            .push_back(result);
        (self.queue.waker)();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use module_api::WorkValue;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn post_wakes_and_closed_sink_drops() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let q = ResultQueue::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        });
        let sink = q.sink(ModuleId("m"), ActivationId(7));
        let s2 = sink.clone();
        std::thread::spawn(move || {
            s2.post(RequestId(1), Ok(WorkValue::Confirmed(true)))
                .unwrap()
        })
        .join()
        .unwrap();
        let got = q.drain();
        assert_eq!(got.len(), 1);
        assert!(got[0].activation == ActivationId(7) && got[0].request == RequestId(1));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        sink.close();
        assert!(
            sink.post(RequestId(2), Ok(WorkValue::Confirmed(true)))
                .is_err()
        );
        assert!(q.drain().is_empty());
    }
}
