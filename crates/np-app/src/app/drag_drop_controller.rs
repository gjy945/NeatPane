//! Port of legacy `src/app/drag_drop_controller.h/.cpp`.
//!
//! Tracks which transport a drag belongs to (in-app OLE loop or an external
//! OLE drag) and resolves drag targets while updating the session.

use windows::Win32::Foundation::POINT;

use crate::core::container::ContainerPtr;
use crate::core::drag_session::DragSession;
use crate::core::drag_target_resolver::{
    CandidateFilter, DragTargetResolution, DragTargetResolver,
};
use crate::core::drop_model::DragSourceList;

/// How the current drag was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DragTransport {
    /// No drag in flight.
    #[default]
    None,
    /// A NeatPane drag routed through its own OLE loop.
    SelfOle,
    /// A drag whose source lives in another application.
    ExternalOle,
}

/// Summary of an external drag payload.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExternalDragSummary {
    /// Number of dropped paths.
    pub file_count: i32,
    /// Whether any dropped path is a shortcut.
    pub has_shortcut: bool,
    /// Whether every dropped path resolves to a folder.
    pub folders_only: bool,
}

/// Drag transport and external payload state.
#[derive(Debug, Default)]
pub struct DragDropController {
    transport: DragTransport,
    self_drag_returned: bool,
    external_summary: ExternalDragSummary,
}

impl DragDropController {
    /// Fresh controller with no active transport.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Legacy `BeginSelfDrag`.
    pub fn begin_self_drag(&mut self) {
        self.transport = DragTransport::SelfOle;
        self.self_drag_returned = false;
        self.external_summary = ExternalDragSummary::default();
    }

    /// Legacy `MarkSelfDragReturned`.
    pub fn mark_self_drag_returned(&mut self) {
        if self.transport == DragTransport::SelfOle {
            self.self_drag_returned = true;
        }
    }

    /// Legacy `EndSelfDrag`.
    pub fn end_self_drag(&mut self) {
        if self.transport == DragTransport::SelfOle {
            self.transport = DragTransport::None;
        }
    }

    /// Legacy `IsSelfDragActive`.
    #[must_use]
    pub fn is_self_drag_active(&self) -> bool {
        self.transport == DragTransport::SelfOle
    }

    /// Legacy `SelfDragReturned`.
    #[must_use]
    pub fn self_drag_returned(&self) -> bool {
        self.self_drag_returned
    }

    /// Legacy `BeginExternalDrag`.
    pub fn begin_external_drag(&mut self, summary: ExternalDragSummary) {
        self.transport = DragTransport::ExternalOle;
        self.self_drag_returned = false;
        self.external_summary = summary;
    }

    /// Legacy `ContinueExternalDrag`.
    pub fn continue_external_drag(&mut self) {
        if self.transport == DragTransport::ExternalOle {
            return;
        }
        self.begin_external_drag(ExternalDragSummary {
            file_count: 1,
            has_shortcut: false,
            folders_only: false,
        });
    }

    /// Legacy `EndExternalDrag`.
    pub fn end_external_drag(&mut self) {
        if self.transport == DragTransport::ExternalOle {
            self.transport = DragTransport::None;
        }
        self.external_summary = ExternalDragSummary::default();
    }

    /// Legacy `IsExternalDragActive`.
    #[must_use]
    pub fn is_external_drag_active(&self) -> bool {
        self.transport == DragTransport::ExternalOle
    }

    /// Legacy `ExternalSummary`.
    #[must_use]
    pub fn external_summary(&self) -> ExternalDragSummary {
        self.external_summary
    }

    /// Legacy `IsTransportActive`.
    #[must_use]
    pub fn is_transport_active(&self) -> bool {
        self.transport != DragTransport::None
    }

    /// Legacy `ResolveInternalTarget`.
    pub fn resolve_internal_target(
        &self,
        containers: &[ContainerPtr],
        point: POINT,
        source: &DragSourceList,
        filter: CandidateFilter<'_>,
        session: &mut DragSession,
    ) -> DragTargetResolution {
        let resolution =
            DragTargetResolver::resolve_internal(containers, point, source, Some(filter));
        session.update_target(resolution.container, resolution.slot, resolution.region);
        resolution
    }

    /// Legacy `ResolveExternalTarget`.
    pub fn resolve_external_target(
        &self,
        containers: &[ContainerPtr],
        point: POINT,
        filter: CandidateFilter<'_>,
        session: &mut DragSession,
    ) -> DragTargetResolution {
        let resolution = DragTargetResolver::resolve_external(containers, point, Some(filter));
        session.update_target(resolution.container, resolution.slot, resolution.region);
        resolution
    }
}
