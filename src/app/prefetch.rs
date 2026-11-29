use std::time::Duration;
use std::time::Instant;

use super::App;

const HOVER_DELAY: Duration = Duration::from_millis(300);

impl App {
    pub(super) fn prefetch_next(&mut self) {
        let next = self
            .data
            .queue
            .peek_next()
            .and_then(|i| self.data.queue.tracks.get(i))
            .map(|track| track.id.clone());
        if let (Some(id), Some(player)) = (next, &self.player) {
            player.prefetch(&id);
        }
    }

    pub(super) fn prefetch_hovered(&mut self) {
        let id = self.selected_track().map(|track| track.id);
        match (id, &self.hover) {
            (Some(id), Some((hovered, since))) if *hovered == id => {
                if since.elapsed() >= HOVER_DELAY
                    && let Some(player) = &self.player
                {
                    player.prefetch(&id);
                }
            }
            (Some(id), _) => self.hover = Some((id, Instant::now())),
            (None, _) => self.hover = None,
        }
    }
}
