//! Test-only hooks that drive the async build path deterministically and inspect the runtime.

use std::thread;

use super::*;

impl HorizonRuntime {
    pub(crate) fn gate_state_code(&self) -> u32 {
        self.gate.state_code()
    }

    /// Enables the real async build path.
    pub(crate) fn enable_async(&mut self) {
        self.force_synchronous_horizon = false;
    }

    /// Installs a worker-less builder for deterministic result timing.
    pub(crate) fn install_stalled_builder(&mut self) {
        self.horizon_builder = Some(HorizonBuilder::stalled_for_tests());
        self.force_synchronous_horizon = false;
    }

    /// Synchronously processes the newest queued request.
    pub(crate) fn run_worker_once(&self) {
        let builder = self.horizon_builder.as_ref().expect("builder installed");
        builder.run_worker_once();
    }

    /// Publishes a result stamped with explicit epochs.
    pub(crate) fn inject_async_result(
        &self,
        eye: D3dxVector3,
        generation: u64,
        request_id: u64,
        configuration: &Configuration,
    ) {
        let params = HorizonParams::from_configuration(*configuration);
        let field = self.height_field.as_ref().expect("field present");
        let table = Arc::new(HorizonTable::build(field, eye, params));
        let builder = self.horizon_builder.as_ref().expect("builder installed");
        builder.publish_result_for_tests(BuiltTable {
            table,
            generation,
            request_id,
        });
    }

    /// Waits for the real worker to publish a result.
    pub(crate) fn flush_worker(&self) {
        if let Some(builder) = self.horizon_builder.as_ref() {
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while !builder.has_result() {
                assert!(Instant::now() < deadline, "horizon worker did not deliver a result in time");
                thread::yield_now();
            }
        }
    }

    pub(crate) fn install_height_field_for_tests(&mut self, field: Option<Arc<TerrainHeightField>>) {
        self.height_field = field;
    }

    pub(crate) fn height_field_for_tests(&self) -> &Option<Arc<TerrainHeightField>> {
        &self.height_field
    }

    pub(crate) fn cached_horizon_for_tests(&self) -> &Option<Arc<HorizonTable>> {
        &self.cached_horizon
    }

    pub(crate) fn generation_for_tests(&self) -> u64 {
        self.horizon_generation
    }

    pub(crate) fn request_id_for_tests(&self) -> u64 {
        self.latest_request_id
    }

    pub(crate) fn has_pending_for_tests(&self) -> bool {
        self.pending_horizon.is_some()
    }

    pub(crate) fn has_builder_for_tests(&self) -> bool {
        self.horizon_builder.is_some()
    }

    pub(crate) fn build_count_for_tests(&self) -> u64 {
        self.horizon_build_count
    }

    pub(crate) fn frame_eye_for_tests(&self) -> Option<D3dxVector3> {
        self.horizon_frame_eye
    }

    pub(crate) fn frame_stats_for_tests(&self) -> &HorizonCullStats {
        &self.horizon_frame_stats
    }

    pub(crate) fn gate_context_available_for_tests(&mut self) {
        self.gate.on_context_available();
    }

    pub(crate) fn gate_warm_adopted_for_tests(&mut self) {
        self.gate.on_warm_adopted();
    }

    pub(crate) fn gate_context_lost_for_tests(&mut self) {
        self.gate.on_context_lost();
    }
}
