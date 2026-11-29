use super::App;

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
}
