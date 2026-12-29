use bevy::{
    diagnostic::{Diagnostic, DiagnosticPath, Diagnostics, RegisterDiagnostic},
    platform::time::Instant,
    prelude::*,
};

/// Measures time (in seconds) spent in the main schedule of every frame
pub struct TimeUsedPlugin;

#[derive(Resource)]
struct FrameStart(Instant);

impl TimeUsedPlugin {
    pub const TIME_USED: DiagnosticPath = DiagnosticPath::const_new("time_used");

    fn time_used_start(mut start: ResMut<FrameStart>) {
        start.0 = Instant::now();
    }
    fn time_used_end(start: Res<FrameStart>, mut diagnostics: Diagnostics) {
        diagnostics.add_measurement(&Self::TIME_USED, || start.0.elapsed().as_secs_f64());
    }
}

impl Plugin for TimeUsedPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(FrameStart(Instant::now()))
            .register_diagnostic(
                Diagnostic::new(Self::TIME_USED).with_max_history_length(20),
            )
            .add_systems(First, Self::time_used_start)
            .add_systems(Last, Self::time_used_end);
    }
}
