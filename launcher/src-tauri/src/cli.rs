//! The command line, with the parameters of `jaxe.ps1`.

/// What the command line changes about every start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `-IrradianceLimit`.
    pub irradiance_limit: bool,
    /// `-Rx6700Test`.
    pub rx6700_test: bool,
    /// `-MeshGuardTest`.
    pub mesh_guard_test: bool,
    /// `-MeshLaneTest`.
    pub mesh_lane_test: bool,
}
