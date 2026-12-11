use std::time::Duration;

use gpui::{App, ElementId, Window};

use super::{MotionStatus, Transition, TransitionId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresencePhase {
    Entering,
    Present,
    Exiting,
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PresenceSample {
    pub phase: PresencePhase,
    pub progress: f32,
    pub status: MotionStatus,
}

impl PresenceSample {
    pub const fn should_render(self) -> bool {
        !matches!(self.phase, PresencePhase::Absent)
    }
}

pub struct Presence {
    id: TransitionId,
    present: bool,
    transition: Transition,
}

impl Presence {
    pub fn new(id: impl Into<TransitionId>, present: bool) -> Self {
        Self {
            id: id.into(),
            present,
            transition: Transition::new(Duration::ZERO),
        }
    }

    pub fn transition(mut self, transition: Transition) -> Self {
        self.transition = transition;
        self
    }

    pub fn sample(self, window: &mut Window, cx: &mut App) -> PresenceSample {
        let id = ElementId::NamedChild(self.id.0.into(), "__presence".into());
        let now = cx.background_executor().now();
        let target = if self.present { 1.0 } else { 0.0 };
        let mut created = false;
        let state = window.use_keyed_state(id, cx, |_, _| {
            created = true;
            PresenceState {
                from: 0.0,
                target,
                started_at: now,
                reversing_factor: 1.0,
                duration: self.transition.duration,
                generation: 0,
            }
        });
        let snapshot = *state.read(cx);

        if cx.reduce_motion() || self.transition.duration.is_zero() {
            if snapshot.from != target || snapshot.target != target {
                state.update(cx, |state, _| {
                    state.from = target;
                    state.target = target;
                    state.started_at = now;
                    state.reversing_factor = 1.0;
                    state.duration = self.transition.duration;
                    state.generation = state.generation.wrapping_add(1);
                });
            }
            return stable_sample(self.present);
        }

        let elapsed = now.saturating_duration_since(snapshot.started_at);
        let (progress, status) = self.transition.progress(elapsed, snapshot.duration);
        let sampled = interpolate(
            snapshot.from,
            snapshot.target,
            self.transition.sample(progress),
        );

        let mut pending_anchor = None;
        let (progress, status) = if snapshot.target != target {
            let reversing = target == snapshot.from;
            let reversing_factor = if reversing {
                (self.transition.sample(progress) * snapshot.reversing_factor
                    + (1.0 - snapshot.reversing_factor))
                    .abs()
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            let duration = self
                .transition
                .duration
                .mul_f64(f64::from(reversing_factor));
            let generation = state.update(cx, |state, _| {
                state.from = sampled;
                state.target = target;
                state.started_at = now;
                state.reversing_factor = reversing_factor;
                state.duration = duration;
                state.generation = state.generation.wrapping_add(1);
                state.generation
            });
            if !duration.is_zero() {
                pending_anchor = Some(generation);
            }
            let (initial, status) = self.transition.progress(Duration::ZERO, duration);
            (
                interpolate(sampled, target, self.transition.sample(initial)),
                status,
            )
        } else if snapshot.from == snapshot.target {
            return stable_sample(self.present);
        } else {
            if created && self.present {
                let generation = state.update(cx, |state, _| {
                    state.generation = state.generation.wrapping_add(1);
                    state.generation
                });
                pending_anchor = Some(generation);
            }
            (sampled, status)
        };

        if let Some(generation) = pending_anchor {
            // Frame 0 构建重型内容（如参数表单/中文排版/GPU 上传）可能耗时数帧；
            // 将计时起点锚定在首帧渲染与提交结束之后，避免 Frame 1 直接跳至末段。
            let anchor_state = state.downgrade();
            window.defer(cx, move |_, cx| {
                let anchored_at = cx.background_executor().now();
                let _ = anchor_state.update(cx, |state, _| {
                    if state.generation == generation {
                        state.started_at = anchored_at;
                    }
                });
            });
        }

        if matches!(status, MotionStatus::Delayed | MotionStatus::Running) {
            window.request_animation_frame();
        }

        if status == MotionStatus::Finished {
            stable_sample(self.present)
        } else {
            PresenceSample {
                phase: if self.present {
                    PresencePhase::Entering
                } else {
                    PresencePhase::Exiting
                },
                progress,
                status,
            }
        }
    }
}

#[derive(Clone, Copy)]
struct PresenceState {
    from: f32,
    target: f32,
    started_at: super::Instant,
    reversing_factor: f32,
    duration: Duration,
    generation: u64,
}

fn stable_sample(present: bool) -> PresenceSample {
    PresenceSample {
        phase: if present {
            PresencePhase::Present
        } else {
            PresencePhase::Absent
        },
        progress: if present { 1.0 } else { 0.0 },
        status: MotionStatus::Finished,
    }
}

fn interpolate(from: f32, to: f32, progress: f32) -> f32 {
    from + (to - from) * progress
}
