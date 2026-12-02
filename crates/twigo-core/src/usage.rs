//! What twigo-describe's usage is given of the poller's samples (ARCHITECTURE 3.6, 4.3).

use twigo_cache::metrics::{Kind, Sample};
use twigo_describe::{Figures, Subject, Used};

pub fn subject(kind: Kind) -> Subject {
    match kind {
        Kind::Pods => Subject::Pod,
        Kind::Nodes => Subject::Node,
    }
}

pub fn figures(sample: &Sample) -> Figures<'_> {
    Figures {
        sampled: sample.sampled,
        cpu: sample.cpu,
        memory: sample.memory,
        containers: sample
            .containers
            .iter()
            .map(|container| Used {
                name: &container.name,
                cpu: container.cpu,
                memory: container.memory,
            })
            .collect(),
    }
}
