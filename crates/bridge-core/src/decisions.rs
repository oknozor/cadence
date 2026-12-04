use crate::model::{Confidence, Decision, TrackMatch};

pub fn match_counts(m: &TrackMatch) -> bool {
    m.library.is_some()
        && m.confidence != Confidence::None
        && (!m.doubtful || m.decision == Some(Decision::Accepted))
}

pub fn is_rejected(m: &TrackMatch) -> bool {
    m.doubtful && m.decision == Some(Decision::Rejected)
}

pub fn keep_decisions(new: &mut [TrackMatch], old: &[TrackMatch]) {
    for m in new.iter_mut().filter(|m| m.doubtful) {
        let original = old
            .iter()
            .find(|o| o.position == m.position && o.track.id == m.track.id);
        let Some(original) = original else { continue };
        let before = original.library.as_ref().map(|s| &s.id);
        if before.is_some() && before == m.library.as_ref().map(|s| &s.id) {
            m.decision = original.decision;
        }
    }
}
