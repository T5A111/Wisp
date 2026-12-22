/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Wisp: how a media element plays a `MediaSource`.
//!
//! The element itself decides what is ready, because it knows the data that
//! the page appended. The player only exists once there is something to play
//! at the wanted position.

use std::time::Duration;

use js::context::JSContext;
use servo_media::player::metadata::Metadata;

use super::*;
use crate::dom::media::mediasource::MediaSource;

/// Seconds of data needed to begin, or to go on after waiting for more.
const ENOUGH_TO_START: f64 = 0.3;
/// With this much left the element waits. The player stops its clock a little
/// later, so that it never does so unnoticed.
const TOO_LITTLE: f64 = 0.15;
/// Seconds after which playback counts as safe.
const COMFORTABLE: f64 = 1.;

impl HTMLMediaElement {
    pub(super) fn attach_media_source(&self, cx: &JSContext, source: &MediaSource) {
        if !source.attach(self) {
            self.resource_selection_algorithm_failure_steps(cx);
            return;
        }
        self.media_source.set(Some(source));
        self.media_source_seek.set(None);
        self.media_source_shown.set(false);
        self.network_state.set(NetworkState::Loading);

        // A page may take its time before it appends anything.
        let this = Trusted::new(self);
        let generation_id = self.generation_id.get();
        self.owner_global()
            .task_manager()
            .media_element_task_source()
            .queue(task!(media_source_attached: move |cx| {
                let this = this.root();
                if generation_id == this.generation_id.get() {
                    this.delay_load_event(cx, false);
                }
            }));
    }

    pub(super) fn detach_media_source(&self) {
        let source = self.media_source.get();
        self.media_source.set(None);
        self.media_source_seek.set(None);
        if let Some(source) = source {
            source.detach();
        }
    }

    /// `endOfStream("network")` and `endOfStream("decode")`.
    pub(crate) fn media_source_failed(&self, cx: &mut JSContext, network: bool) {
        if self.in_error_state() {
            return;
        }
        if self.ready_state.get() == ReadyState::HaveNothing {
            self.media_data_processing_failure_steps(cx);
        } else {
            self.media_data_processing_fatal_steps(
                cx,
                if network {
                    MEDIA_ERR_NETWORK
                } else {
                    MEDIA_ERR_DECODE
                },
            );
        }
    }

    /// Follows a change of the appended data, the duration or the position.
    pub(crate) fn media_source_changed(&self, cx: &mut JSContext) {
        let Some(source) = self.media_source.get() else {
            return;
        };
        if self.in_error_state() {
            return;
        }
        let data = source.data().clone();

        if self.ready_state.get() == ReadyState::HaveNothing {
            let Some(overview) = data.overview() else {
                return;
            };
            self.playback_metadata_updated(
                cx,
                &Metadata {
                    duration: Duration::try_from_secs_f64(data.duration()).ok(),
                    width: overview.width,
                    height: overview.height,
                    format: String::new(),
                    is_seekable: true,
                    video_tracks: vec![String::new(); overview.video_tracks],
                    audio_tracks: vec![String::new(); overview.audio_tracks],
                    is_live: false,
                    title: None,
                },
            );
        } else if !data.duration().is_nan() && data.duration() != self.duration.get() {
            self.playback_duration_changed(Duration::try_from_secs_f64(data.duration()).ok());
            if let Some(player) = &*self.player.borrow() {
                player
                    .lock()
                    .unwrap()
                    .set_media_source_duration(data.duration());
            }
        }

        let position = self.current_playback_position.get();
        data.set_playhead(position);
        let ready = |time| data.ahead(time).is_some_and(|ahead| ahead >= ENOUGH_TO_START);
        if self.player.borrow().is_none() {
            // A decoder without data would keep the pipeline busy, and it
            // could not even be told to seek.
            if ready(position) {
                if self
                    .create_media_player(&Resource::MediaSource(DomRoot::from_ref(&*source)))
                    .is_err()
                {
                    self.media_source_failed(cx, false);
                    return;
                }
                self.media_source_seek.set((position > 0.).then_some(position));
            }
        }
        if let Some(time) = self.media_source_seek.get() &&
            ready(time) &&
            let Some(player) = &*self.player.borrow()
        {
            self.media_source_seek.set(None);
            if let Err(error) = player.lock().unwrap().seek(time) {
                error!("Could not seek player: {error:?}");
            }
        }

        self.update_media_source_ready_state(cx);
    }

    fn update_media_source_ready_state(&self, cx: &mut JSContext) {
        let present = self.ready_state.get();
        let Some(source) = self.media_source.get() else {
            return;
        };
        if present == ReadyState::HaveNothing {
            return;
        }
        if present == ReadyState::HaveCurrentData && self.ended_playback(LoopCondition::Ignored) {
            return;
        }
        let state = if self.seeking.get() || !self.media_source_shown.get() {
            ReadyState::HaveMetadata
        } else {
            let ahead = source
                .data()
                .ahead(self.current_playback_position.get())
                .unwrap_or_default();
            let needed = if present > ReadyState::HaveCurrentData {
                TOO_LITTLE
            } else {
                ENOUGH_TO_START
            };
            if ahead < needed {
                ReadyState::HaveCurrentData
            } else if ahead < COMFORTABLE && present != ReadyState::HaveEnoughData {
                ReadyState::HaveFutureData
            } else {
                ReadyState::HaveEnoughData
            }
        };
        self.change_ready_state(cx, state);
        if state == ReadyState::HaveMetadata {
            // Nothing in the change of state stops the player in this case.
            self.update_media_state();
        }
    }

    /// The player has something to show.
    pub(super) fn media_source_player_state_changed(&self, cx: &mut JSContext) {
        if !self.media_source_shown.replace(true) {
            self.media_source_changed(cx);
        }
    }

    /// Asks for a seek, which happens when there is data at the new position.
    pub(super) fn seek_media_source(&self, time: f64) {
        self.media_source_seek.set(Some(time));
        let this = Trusted::new(self);
        let generation_id = self.generation_id.get();
        self.owner_global()
            .task_manager()
            .media_element_task_source()
            .queue(task!(seek_media_source: move |cx| {
                let this = this.root();
                if generation_id == this.generation_id.get() {
                    this.media_source_changed(cx);
                }
            }));
    }
}
