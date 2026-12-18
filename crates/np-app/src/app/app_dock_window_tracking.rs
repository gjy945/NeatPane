//! Port of the legacy `src/app/app_dock_window_tracking.cpp`.
//!
//! Running-window discovery, visual state and activation behavior.

use std::collections::{HashMap, HashSet};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetAncestor, GetForegroundWindow, GetLastActivePopup, GetWindow,
    GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, SetForegroundWindow, SetWindowPos, ShowWindowAsync, SwitchToThisWindow,
    GA_ROOT, GWL_EXSTYLE, GW_OWNER, HWND_TOP, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOW,
    WS_EX_NOACTIVATE,
};

use crate::app::app_dock_window_control::dock_item_window_key;
use crate::app::desktop_app::{
    DesktopApp, DockAppIdentity, DockAppIdentityKind, DockRunningAppInfo,
    DockWindowActivationObservation, DockWindowActivationOutcome, DockWindowInfo,
    DockWindowVisualState, FloatingDockCloseFocusPolicy,
};
use crate::app::dock_platform_helpers::{
    create_dock_window_icon_bitmap, dock_windows_share_activation_group,
    dock_windows_share_application_identity, is_dock_path_inside_directory,
    is_dock_steam_app_running, is_dock_task_window, query_dock_window_app_user_model_id,
    query_dock_window_executable_path, request_dock_window_minimize,
    should_skip_synchronous_window_activation,
};
use crate::constants::DOCK_WINDOW_ACTIVATION_OBSERVATION_INTERVAL_MS;
use crate::dock_window_rules::{
    is_dock_window_activation_popup_eligible, is_dock_window_synchronous_activation_safe,
    needs_dock_restore_request_fallback, requires_floating_dock_minimize_capture_isolation,
    resolve_dock_click_action, resolve_dock_window_activation_observation_action,
    resolve_dock_window_preview_click_action, should_animate_dock_window_restore,
    should_retry_dock_window_foreground_activation, should_suppress_dock_window_command,
    should_switch_dock_window_after_show, DockClickAction, DockWindowActivationObservationAction,
};
use crate::dock_window_transition::{
    DockWindowRestoreTransitionPhase, DockWindowTransitionCapturePolicy, DockWindowTransitionDirection,
};
use crate::utils::is_rect_empty_rect;

const DOCK_WINDOW_ACTIVATION_RETRY_DURATION_MS: u64 = 1000;

fn window_valid(window: HWND) -> bool {
    !window.0.is_null() && unsafe { IsWindow(Some(window)) }.as_bool()
}

fn path_file_name(path: &str) -> &str {
    path.rfind(['\\', '/'])
        .map_or(path, |index| &path[index + 1..])
}

struct ScopedDockInputQueueAttachment {
    first_thread: u32,
    second_thread: u32,
    attached: bool,
}

impl ScopedDockInputQueueAttachment {
    fn new(first_thread: u32, second_thread: u32) -> Self {
        let attached = first_thread != 0
            && second_thread != 0
            && first_thread != second_thread
            // SAFETY: shares the thread input queues for the scoped lifetime.
            && unsafe { AttachThreadInput(first_thread, second_thread, true) }.as_bool();
        Self {
            first_thread,
            second_thread,
            attached,
        }
    }
}

impl Drop for ScopedDockInputQueueAttachment {
    fn drop(&mut self) {
        if self.attached {
            // SAFETY: detaches the attachment created in `new`.
            unsafe {
                let _ = AttachThreadInput(self.first_thread, self.second_thread, false);
            }
        }
    }
}

fn resolve_dock_window_activation_target(target: HWND) -> HWND {
    if !window_valid(target) {
        return HWND::default();
    }
    // SAFETY: window handle query.
    let popup = unsafe { GetLastActivePopup(target) };
    let popup_valid = window_valid(popup);
    let eligible = is_dock_window_activation_popup_eligible(
        popup_valid,
        popup_valid && unsafe { IsWindowVisible(popup) }.as_bool(),
        popup_valid && unsafe { IsIconic(popup) }.as_bool(),
        popup_valid
            && (unsafe { GetWindowLongPtrW(popup, GWL_EXSTYLE) } as u32
                & WS_EX_NOACTIVATE.0)
                != 0,
    );
    if !eligible {
        return target;
    }
    popup
}

fn is_dock_window_activation_foreground(target: HWND, activation_target: HWND) -> bool {
    // SAFETY: plain foreground query.
    let foreground = unsafe { GetForegroundWindow() };
    dock_windows_share_activation_group(target, foreground)
        || dock_windows_share_activation_group(activation_target, foreground)
}

fn activate_dock_window_foreground(
    target: HWND,
    activation_target: HWND,
    synchronous_activation_safe: bool,
) -> bool {
    if !window_valid(target) || !window_valid(activation_target) {
        return false;
    }
    if is_dock_window_activation_foreground(target, activation_target) {
        return true;
    }

    // First use the ordinary task-switch path. It is sufficient when the
    // Dock process received the most recent user input and avoids sharing
    // input queues in the common case.
    if synchronous_activation_safe {
        // SAFETY: both windows were validated.
        unsafe {
            SwitchToThisWindow(target, false);
            if activation_target != target {
                SwitchToThisWindow(activation_target, false);
            }
            let _ = BringWindowToTop(activation_target);
            let _ = SetForegroundWindow(activation_target);
        }
    } else {
        // SAFETY: both windows were validated.
        unsafe {
            let _ = SetForegroundWindow(activation_target);
        }
    }
    if is_dock_window_activation_foreground(target, activation_target) {
        return true;
    }
    if !should_retry_dock_window_foreground_activation(false, synchronous_activation_safe) {
        return false;
    }

    // A desktop-layer/no-activate Dock is not always the foreground process,
    // so Windows may reject SetForegroundWindow even though the user clicked
    // it. Temporarily share the caller, current foreground, and target input
    // queues, then perform and verify the activation while their active-window
    // and Z-order state is shared. RAII guarantees every successful attach is
    // detached on all exits.
    // SAFETY: plain thread and window queries.
    let current_thread = unsafe { GetCurrentThreadId() };
    // SAFETY: plain foreground query.
    let current_foreground = unsafe { GetForegroundWindow() };
    // SAFETY: plain thread id query.
    let foreground_thread = if current_foreground.0.is_null() {
        0
    } else {
        unsafe { GetWindowThreadProcessId(current_foreground, None) }
    };
    // SAFETY: plain thread id query.
    let target_thread = unsafe { GetWindowThreadProcessId(activation_target, None) };
    let _foreground_attachment =
        ScopedDockInputQueueAttachment::new(current_thread, foreground_thread);
    let _target_attachment = ScopedDockInputQueueAttachment::new(current_thread, target_thread);

    // SAFETY: both windows were validated.
    unsafe {
        let _ = SetWindowPos(
            activation_target,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = BringWindowToTop(activation_target);
        let _ = SetForegroundWindow(activation_target);
        let _ = SetActiveWindow(activation_target);
    }
    is_dock_window_activation_foreground(target, activation_target)
}

fn request_dock_window_show(target: HWND, was_minimized: bool) {
    if !window_valid(target) {
        return;
    }
    let show_command = if was_minimized {
        windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD(
            crate::app::dock_platform_helpers::dock_restore_show_command(target),
        )
    } else {
        SW_SHOW
    };
    // SAFETY: the window was validated.
    let show_accepted = unsafe { ShowWindowAsync(target, show_command) }.as_bool();
    if needs_dock_restore_request_fallback(was_minimized, show_accepted)
        && !should_skip_synchronous_window_activation(target)
    {
        // SAFETY: the window was validated.
        unsafe { SwitchToThisWindow(target, false) };
    }
}

fn execute_dock_preview_command(
    app: &mut DesktopApp,
    window: HWND,
    action: DockClickAction,
    anchor: RECT,
    capture_policy: DockWindowTransitionCapturePolicy,
) -> bool {
    if !window_valid(window) {
        return false;
    }
    if !is_rect_empty_rect(&anchor)
        && app.activate_or_toggle_dock_window(window, Some(action), HWND::default(), Some(anchor), capture_policy)
    {
        return true;
    }
    app.activate_dock_window_from_preview(window);
    true
}

impl DesktopApp {
    /// Legacy `ActivateDockWindowAfterShow`.
    pub(crate) fn activate_dock_window_after_show(
        &mut self,
        target: HWND,
        was_minimized: bool,
    ) -> DockWindowActivationOutcome {
        let mut outcome = DockWindowActivationOutcome::default();
        if !window_valid(target) {
            return outcome;
        }
        // SAFETY: the window was validated.
        outcome.restored = !was_minimized || !unsafe { IsIconic(target) }.as_bool();
        if !outcome.restored || !window_valid(target) {
            return outcome;
        }

        let activation_target = resolve_dock_window_activation_target(target);
        outcome.synchronous_activation_safe = window_valid(activation_target)
            && is_dock_window_synchronous_activation_safe(
                !should_skip_synchronous_window_activation(target),
                !should_skip_synchronous_window_activation(activation_target),
            );
        if should_switch_dock_window_after_show(was_minimized, outcome.restored) {
            outcome.foreground = activate_dock_window_foreground(
                target,
                activation_target,
                outcome.synchronous_activation_safe,
            );
        }
        outcome
    }

    /// Legacy `RequestDockWindowActivation`.
    pub(crate) fn request_dock_window_activation(
        &mut self,
        target: HWND,
        was_minimized: bool,
    ) -> DockWindowActivationOutcome {
        self.cancel_all_dock_window_activation_observations();
        request_dock_window_show(target, was_minimized);
        self.begin_dock_window_activation_observation(target, was_minimized);
        let outcome = self.activate_dock_window_after_show(target, was_minimized);
        self.update_dock_window_activation_observation(target, &outcome);
        outcome
    }

    /// Legacy `BeginDockWindowActivationObservation`.
    pub(crate) fn begin_dock_window_activation_observation(
        &mut self,
        target: HWND,
        awaiting_restore: bool,
    ) {
        if !window_valid(target) {
            return;
        }
        self.dock_window_activation_observations.insert(
            target.0 as isize,
            DockWindowActivationObservation {
                awaiting_restore,
                activation_retry_deadline: 0,
            },
        );
        if self.dock_window_activation_observation_token != 0 {
            return;
        }
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            self.dock_window_activation_observations.clear();
            return;
        }
        let token = self.scheduler.schedule_interval(
            DOCK_WINDOW_ACTIVATION_OBSERVATION_INTERVAL_MS,
            Some(Box::new(move |token| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                app.on_dock_window_activation_observation_timer(token);
            })),
        );
        self.dock_window_activation_observation_token = token;
        if token == 0 {
            self.dock_window_activation_observations.clear();
        }
    }

    /// Legacy `UpdateDockWindowActivationObservation`.
    pub(crate) fn update_dock_window_activation_observation(
        &mut self,
        target: HWND,
        outcome: &DockWindowActivationOutcome,
    ) {
        let key = target.0 as isize;
        let Some(observation) = self
            .dock_window_activation_observations
            .get_mut(&key)
        else {
            return;
        };
        if !outcome.restored {
            return;
        }
        if outcome.foreground || !outcome.synchronous_activation_safe {
            self.cancel_dock_window_activation_observation(target);
            return;
        }
        observation.awaiting_restore = false;
        if observation.activation_retry_deadline == 0 {
            // SAFETY: plain tick count query.
            observation.activation_retry_deadline =
                unsafe { GetTickCount64() } + DOCK_WINDOW_ACTIVATION_RETRY_DURATION_MS;
        }
    }

    /// Legacy `CancelDockWindowActivationObservation`.
    pub(crate) fn cancel_dock_window_activation_observation(&mut self, target: HWND) {
        if !target.0.is_null() {
            // SAFETY: plain ancestor query.
            let root = if window_valid(target) {
                unsafe { GetAncestor(target, GA_ROOT) }
            } else {
                HWND::default()
            };
            let key = if root.0.is_null() {
                target.0 as isize
            } else {
                root.0 as isize
            };
            self.dock_window_activation_observations.remove(&key);
        }
        if !self.dock_window_activation_observations.is_empty()
            || self.dock_window_activation_observation_token == 0
        {
            return;
        }
        let token = self.dock_window_activation_observation_token;
        self.dock_window_activation_observation_token = 0;
        self.scheduler.cancel(token);
    }

    /// Legacy `CancelAllDockWindowActivationObservations`.
    pub(crate) fn cancel_all_dock_window_activation_observations(&mut self) {
        self.dock_window_activation_observations.clear();
        if self.dock_window_activation_observation_token == 0 {
            return;
        }
        let token = self.dock_window_activation_observation_token;
        self.dock_window_activation_observation_token = 0;
        self.scheduler.cancel(token);
    }

    /// Legacy `OnDockWindowActivationObservationTimer`.
    pub(crate) fn on_dock_window_activation_observation_timer(
        &mut self,
        token: crate::ui_animation_scheduler::UiScheduleToken,
    ) {
        if token == 0 || token != self.dock_window_activation_observation_token {
            return;
        }

        // SAFETY: plain tick count query.
        let now = unsafe { GetTickCount64() };
        let targets: Vec<isize> = self
            .dock_window_activation_observations
            .keys()
            .copied()
            .collect();

        for key in targets {
            let Some(observation) = self
                .dock_window_activation_observations
                .get(&key)
                .copied()
            else {
                continue;
            };
            let target = HWND(key as *mut core::ffi::c_void);
            let valid = window_valid(target);
            let foreground =
                valid && is_dock_window_activation_foreground(target, target);
            let root_window_safe =
                valid && !should_skip_synchronous_window_activation(target);
            let retry_expired = observation.activation_retry_deadline != 0
                && now >= observation.activation_retry_deadline;
            let close_pending = valid && self.is_dock_window_close_pending(target);
            let iconic = valid && unsafe { IsIconic(target) }.as_bool();
            let action = resolve_dock_window_activation_observation_action(
                valid,
                close_pending,
                root_window_safe,
                observation.awaiting_restore,
                iconic,
                foreground,
                retry_expired,
            );
            if action == DockWindowActivationObservationAction::Stop {
                self.cancel_dock_window_activation_observation(target);
                continue;
            }
            if action == DockWindowActivationObservationAction::WaitForRestore {
                continue;
            }

            if let Some(observation) = self
                .dock_window_activation_observations
                .get_mut(&key)
            {
                observation.awaiting_restore = false;
            }
            let outcome = self.activate_dock_window_after_show(target, true);
            self.update_dock_window_activation_state(
                target,
                outcome.restored,
                outcome.foreground,
            );
            self.update_dock_window_activation_observation(target, &outcome);
        }
    }

    /// Legacy `GetDockWindowVisualState`.
    #[must_use]
    pub(crate) fn get_dock_window_visual_state(&self, item_index: usize) -> DockWindowVisualState {
        if self.items.get(item_index).is_none() {
            return DockWindowVisualState::Closed;
        }
        self.ensure_item_lookup_cache();
        let cache = self.item_lookup_cache.borrow();
        let Some(key) = cache
            .as_ref()
            .and_then(|cache| cache.window_keys.get(item_index))
            .map(String::as_str)
        else {
            return DockWindowVisualState::Closed;
        };
        let Some(found) = self.dock_running_windows.get(key) else {
            return DockWindowVisualState::Closed;
        };
        if !found.running {
            return DockWindowVisualState::Closed;
        }
        if window_valid(found.window) {
            // SAFETY: the window was validated.
            if unsafe { IsIconic(found.window) }.as_bool() {
                return DockWindowVisualState::Minimized;
            }
            // A click on a non-maximized window can move foreground ownership
            // to the desktop/Dock before this handler runs. Keep using the
            // indicator state captured by the window refresh instead of
            // reclassifying that click as Activate.
            if found.foreground {
                return DockWindowVisualState::Foreground;
            }
        }
        DockWindowVisualState::Running
    }

    /// Legacy `RefreshDockRunningWindows`.
    pub(crate) fn refresh_dock_running_windows(
        &mut self,
        invalidate_changed: bool,
        preferred_window: HWND,
    ) {
        #[derive(Clone)]
        struct DockWindowTarget {
            key: String,
            identity: DockAppIdentity,
            best: DockWindowInfo,
            score: i32,
        }
        #[derive(Default)]
        struct RunningWindowCandidate {
            identity_key: String,
            title: String,
            executable_path: String,
            app_user_model_id: String,
            window: HWND,
            minimized: bool,
            foreground: bool,
            score: i32,
        }

        self.prune_dock_pending_close_windows();

        let dock_item_references: Vec<String> = self
            .dock_entries
            .iter()
            .filter(|entry| entry.entry_type == crate::types::DockEntryType::DesktopItem)
            .map(|entry| entry.reference.clone())
            .collect();
        let mut item_indices: HashSet<usize> = HashSet::new();
        for reference in &dock_item_references {
            if let Some(item_index) = self.find_item_index_by_key(reference) {
                item_indices.insert(item_index);
            }
        }
        for item_index in self.get_frequent_dock_item_indices() {
            if item_index < self.items.len() {
                item_indices.insert(item_index);
            }
        }

        let mut targets: Vec<DockWindowTarget> = Vec::with_capacity(item_indices.len());
        for item_index in item_indices {
            let identity = self.resolve_dock_app_identity(item_index);
            if identity.kind == DockAppIdentityKind::None {
                continue;
            }
            targets.push(DockWindowTarget {
                key: dock_item_window_key(&self.items[item_index]),
                identity,
                best: DockWindowInfo::default(),
                score: -1,
            });
        }

        let mut fixed_identities: Vec<DockAppIdentity> = Vec::new();
        for reference in &dock_item_references {
            let Some(item_index) = self.find_item_index_by_key(reference) else {
                continue;
            };
            let identity = self.resolve_dock_app_identity(item_index);
            if identity.kind != DockAppIdentityKind::None {
                fixed_identities.push(identity);
            }
        }
        let mut running_candidates: Vec<RunningWindowCandidate> = Vec::new();
        let mut running_candidate_indices: HashMap<String, usize> = HashMap::new();

        // SAFETY: plain window queries.
        let preferred_root = if window_valid(preferred_window) {
            unsafe { GetAncestor(preferred_window, GA_ROOT) }
        } else {
            HWND::default()
        };
        let actual_foreground = self.resolve_dock_semantic_foreground_window();
        let scoring_foreground = if preferred_root.0.is_null() {
            actual_foreground
        } else {
            preferred_root
        };

        if self.general_settings.dock_enabled {
            // SAFETY: plain process id query.
            let current_process = unsafe { GetCurrentProcessId() };
            let mut process_paths: HashMap<u32, String> = HashMap::new();
            for window in crate::utils::enum_top_level_windows() {
                if !is_dock_task_window(window)
                    || self
                        .dock_pending_close_windows
                        .contains_key(&(window.0 as isize))
                {
                    continue;
                }

                let mut process_id: u32 = 0;
                // SAFETY: plain window query.
                unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
                if process_id == 0 || process_id == current_process {
                    continue;
                }
                let executable_path = process_paths
                    .entry(process_id)
                    .or_insert_with(|| query_dock_window_executable_path(window))
                    .clone();
                let app_user_model_id = query_dock_window_app_user_model_id(window);

                let mut cloaked: u32 = 0;
                // SAFETY: writable attribute buffer.
                let is_cloaked = unsafe {
                    DwmGetWindowAttribute(
                        window,
                        DWMWA_CLOAKED,
                        (&mut cloaked as *mut u32).cast(),
                        std::mem::size_of::<u32>() as u32,
                    )
                }
                .is_ok()
                    && cloaked != 0;
                let mut score = if dock_windows_share_activation_group(
                    window,
                    scoring_foreground,
                ) {
                    1000
                } else {
                    0
                };
                if !is_cloaked {
                    score += 100;
                }
                // SAFETY: plain window queries.
                if !unsafe { IsIconic(window) }.as_bool() {
                    score += 20;
                }
                // SAFETY: plain parent query.
                if unsafe { GetWindow(window, GW_OWNER) }.is_err() {
                    score += 10;
                }

                for target in &mut targets {
                    let executable_matches = !target.identity.executable_path.is_empty()
                        && executable_path == target.identity.executable_path;
                    let app_id_matches = !target.identity.app_user_model_id.is_empty()
                        && app_user_model_id == target.identity.app_user_model_id;
                    let steam_path_matches = target.identity.kind == DockAppIdentityKind::Steam
                        && is_dock_path_inside_directory(
                            &executable_path,
                            &target.identity.steam_install_directory,
                        );
                    let identity_matches = match target.identity.kind {
                        DockAppIdentityKind::Executable => executable_matches,
                        DockAppIdentityKind::Applications => app_id_matches,
                        DockAppIdentityKind::Steam => app_id_matches || steam_path_matches,
                        DockAppIdentityKind::None => false,
                    };
                    if !identity_matches || score <= target.score {
                        continue;
                    }
                    // SAFETY: plain window queries.
                    target.best = DockWindowInfo {
                        window,
                        minimized: unsafe { IsIconic(window) }.as_bool(),
                        running: true,
                        foreground: dock_windows_share_activation_group(
                            window,
                            actual_foreground,
                        ),
                    };
                    target.score = score;
                }

                if is_cloaked || executable_path.is_empty() {
                    continue;
                }
                let mut fixed = false;
                for identity in &fixed_identities {
                    let executable_matches = !identity.executable_path.is_empty()
                        && executable_path == identity.executable_path;
                    let app_id_matches = !identity.app_user_model_id.is_empty()
                        && app_user_model_id == identity.app_user_model_id;
                    let steam_path_matches = identity.kind == DockAppIdentityKind::Steam
                        && is_dock_path_inside_directory(
                            &executable_path,
                            &identity.steam_install_directory,
                        );
                    fixed = match identity.kind {
                        DockAppIdentityKind::Executable => executable_matches,
                        DockAppIdentityKind::Applications => app_id_matches,
                        DockAppIdentityKind::Steam => app_id_matches || steam_path_matches,
                        DockAppIdentityKind::None => false,
                    };
                    if fixed {
                        break;
                    }
                }
                if fixed {
                    continue;
                }

                let identity_key = if !app_user_model_id.is_empty() {
                    format!("AUMID:{app_user_model_id}")
                } else {
                    format!("EXE:{executable_path}")
                };
                let mut title_buffer = [0u16; 512];
                // SAFETY: writable title buffer.
                let length = unsafe { GetWindowTextW(window, &mut title_buffer) };
                let mut title =
                    String::from_utf16_lossy(&title_buffer[..length.max(0) as usize]);
                if title.is_empty() {
                    title = path_file_name(&executable_path).to_string();
                }

                // SAFETY: plain window query.
                let minimized = unsafe { IsIconic(window) }.as_bool();
                let foreground =
                    dock_windows_share_activation_group(window, actual_foreground);
                if let Some(&index) = running_candidate_indices.get(&identity_key) {
                    let candidate = &mut running_candidates[index];
                    if score > candidate.score {
                        candidate.title = title;
                        candidate.window = window;
                        candidate.minimized = minimized;
                        candidate.foreground = foreground;
                        candidate.score = score;
                    }
                } else {
                    running_candidate_indices.insert(identity_key.clone(), running_candidates.len());
                    running_candidates.push(RunningWindowCandidate {
                        identity_key,
                        title,
                        executable_path,
                        app_user_model_id,
                        window,
                        minimized,
                        foreground,
                        score,
                    });
                }
            }
        }

        let mut updated: HashMap<String, DockWindowInfo> = HashMap::new();
        for target in &targets {
            if !target.best.window.0.is_null() {
                updated.insert(target.key.clone(), target.best);
            } else if target.identity.kind == DockAppIdentityKind::Steam
                && is_dock_steam_app_running(&target.identity.steam_app_id)
            {
                updated.insert(
                    target.key.clone(),
                    DockWindowInfo {
                        window: HWND::default(),
                        minimized: false,
                        running: true,
                        foreground: false,
                    },
                );
            }
        }

        let mut changed = updated.len() != self.dock_running_windows.len();
        if !changed {
            for (key, state) in &updated {
                let Some(old) = self.dock_running_windows.get(key) else {
                    changed = true;
                    break;
                };
                if old.window != state.window
                    || old.minimized != state.minimized
                    || old.running != state.running
                    || old.foreground != state.foreground
                {
                    changed = true;
                    break;
                }
            }
        }
        self.dock_running_windows = updated;

        // EnumWindows does not promise a stable order. Keep surviving
        // applications in their existing Dock positions and append only
        // genuinely new ones.
        if running_candidates.len() > 1 && !self.dock_unpinned_running_apps.is_empty() {
            let mut stable_candidates: Vec<RunningWindowCandidate> =
                Vec::with_capacity(running_candidates.len());
            let mut consumed = vec![false; running_candidates.len()];
            for existing in &self.dock_unpinned_running_apps {
                let Some(&index) = running_candidate_indices.get(&existing.identity_key) else {
                    continue;
                };
                if index >= running_candidates.len() || consumed[index] {
                    continue;
                }
                consumed[index] = true;
                stable_candidates.push(std::mem::take(&mut running_candidates[index]));
            }
            for (index, candidate) in running_candidates.into_iter().enumerate() {
                if !consumed[index] {
                    stable_candidates.push(candidate);
                }
            }
            running_candidates = stable_candidates;
        }

        let mut running_apps: Vec<DockRunningAppInfo> =
            Vec::with_capacity(running_candidates.len());
        let mut reused = vec![false; self.dock_unpinned_running_apps.len()];
        for candidate in running_candidates {
            let mut info = DockRunningAppInfo {
                identity_key: candidate.identity_key,
                title: candidate.title,
                executable_path: candidate.executable_path,
                app_user_model_id: candidate.app_user_model_id,
                window: candidate.window,
                minimized: candidate.minimized,
                foreground: candidate.foreground,
                ..Default::default()
            };
            for (index, old) in self.dock_unpinned_running_apps.iter_mut().enumerate() {
                if reused[index] || old.identity_key != info.identity_key {
                    continue;
                }
                info.icon_bitmap = old.icon_bitmap;
                info.icon_bitmap_size = old.icon_bitmap_size;
                info.selected = old.selected;
                old.icon_bitmap = None;
                reused[index] = true;
                break;
            }
            if info.icon_bitmap.is_none() {
                if let Some((bitmap, size)) = create_dock_window_icon_bitmap(
                    info.window,
                    &info.executable_path,
                    &info.app_user_model_id,
                ) {
                    info.icon_bitmap = Some(bitmap);
                    info.icon_bitmap_size = size;
                }
            }
            running_apps.push(info);
        }

        let mut running_layout_changed =
            running_apps.len() != self.dock_unpinned_running_apps.len();
        let mut running_visual_changed = running_layout_changed;
        if !running_layout_changed {
            for (old, current) in self
                .dock_unpinned_running_apps
                .iter()
                .zip(running_apps.iter())
            {
                if old.identity_key != current.identity_key {
                    running_layout_changed = true;
                }
                if old.window != current.window
                    || old.minimized != current.minimized
                    || old.foreground != current.foreground
                    || old.title != current.title
                {
                    running_visual_changed = true;
                }
            }
        }
        let mut retired_icons = Vec::new();
        for old in &mut self.dock_unpinned_running_apps {
            if let Some(bitmap) = old.icon_bitmap.take() {
                retired_icons.push(bitmap);
            }
        }
        for bitmap in retired_icons {
            self.erase_d2d_icon_cache_for_bitmap(bitmap);
            // SAFETY: the bitmap is owned here.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::DeleteObject(bitmap.into());
            }
        }
        self.dock_unpinned_running_apps = running_apps;

        if running_layout_changed {
            self.invalidate_dock_containers();
            self.invalidate_drag_static_scene();
        }

        if (changed || running_visual_changed) && invalidate_changed && !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                    Some(self.hwnd),
                    None,
                    running_layout_changed,
                );
            }
        }
        self.dock_running_windows_foreground_tick =
            crate::app::app_taskbar_integration::DOCK_FOREGROUND_CHANGED_TICK
                .load(std::sync::atomic::Ordering::Relaxed);
        self.dock_running_windows_state_tick =
            crate::app::app_taskbar_integration::DOCK_WINDOW_LIST_CHANGED_TICK
                .load(std::sync::atomic::Ordering::Relaxed);
        // SAFETY: reads the system tick counter.
        self.dock_running_windows_refresh_tick =
            unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
    }

    /// Legacy `ActivateOrToggleDockItem`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn activate_or_toggle_dock_item(
        &mut self,
        item_index: usize,
        pressed_action: Option<DockClickAction>,
        pressed_target: HWND,
        pressed_anchor_screen: Option<RECT>,
        minimize_capture_policy: DockWindowTransitionCapturePolicy,
    ) -> bool {
        self.dismiss_dock_window_preview_until_leave();
        if item_index >= self.items.len() {
            return false;
        }
        let requested_identity = self.resolve_dock_app_identity(item_index);
        if should_suppress_dock_window_command(
            self.is_dock_app_close_pending(&requested_identity),
        ) {
            return true;
        }

        let mut action = pressed_action.unwrap_or(DockClickAction::None);
        if action == DockClickAction::Launch {
            return self.launch_desktop_item(item_index, true);
        }

        let mut preferred_window = HWND::default();
        if window_valid(pressed_target) {
            // SAFETY: plain ancestor query.
            let mut root = unsafe { GetAncestor(pressed_target, GA_ROOT) };
            if root.0.is_null() {
                root = pressed_target;
            }
            preferred_window = root;
        }
        if preferred_window.0.is_null() {
            let identity = self.resolve_dock_app_identity(item_index);
            if identity.kind == DockAppIdentityKind::None {
                return self.launch_desktop_item(item_index, true);
            }
        }

        let key = dock_item_window_key(&self.items[item_index]);
        if !preferred_window.0.is_null() {
            if let Some(found) = self.dock_running_windows.get_mut(&key) {
                found.window = preferred_window;
                found.running = true;
            } else {
                self.dock_running_windows.insert(
                    key.clone(),
                    DockWindowInfo {
                        window: preferred_window,
                        // SAFETY: the window was validated above.
                        minimized: unsafe { IsIconic(preferred_window) }.as_bool(),
                        running: true,
                        foreground: false,
                    },
                );
            }
        } else if self
            .dock_running_windows
            .get(&key)
            .is_none_or(|info| !window_valid(info.window))
        {
            // Button-down already records the exact window for normal Dock
            // clicks. Only fall back to the expensive all-window scan when
            // that cached target is genuinely unavailable or stale.
            self.refresh_dock_running_windows(false, HWND::default());
        }
        let Some(found) = self.dock_running_windows.get(&key).copied() else {
            if action == DockClickAction::Minimize {
                return false;
            }
            return self.launch_desktop_item(item_index, true);
        };
        if !window_valid(found.window) {
            if action == DockClickAction::Minimize {
                return false;
            }
            return self.launch_desktop_item(item_index, true);
        }

        let target = if !preferred_window.0.is_null() {
            preferred_window
        } else {
            found.window
        };
        if let Some(transition) = self.dock_window_transition.as_mut() {
            if transition.is_active() && !transition.is_active_for(target) {
                transition.cancel();
            }
        }
        // SAFETY: the target was validated.
        let minimized = unsafe { IsIconic(target) }.as_bool();
        if let Some(found) = self.dock_running_windows.get_mut(&key) {
            found.window = target;
            found.minimized = minimized;
        }
        if action == DockClickAction::None {
            action = resolve_dock_click_action(found.running, minimized, found.foreground);
        }
        let (transition_active_for_target, active_transition_direction) =
            self.dock_window_transition.as_ref().map_or(
                (false, DockWindowTransitionDirection::Minimize),
                |transition| {
                    if transition.is_active_for(target) {
                        (true, transition.direction())
                    } else {
                        (false, DockWindowTransitionDirection::Minimize)
                    }
                },
            );
        if transition_active_for_target {
            action = if active_transition_direction == DockWindowTransitionDirection::Minimize {
                DockClickAction::Restore
            } else {
                DockClickAction::Minimize
            };
        }
        let transition_keep_below_window = if self.floating_dock_visible
            && !self.floating_dock_hwnd.0.is_null()
            && unsafe { IsWindowVisible(self.floating_dock_hwnd) }.as_bool()
        {
            Some(self.floating_dock_hwnd)
        } else {
            None
        };

        // The action comes from the indicator under the pointer at
        // button-down. Do not infer it again from GetForegroundWindow()
        // during button-up.
        if action == DockClickAction::Minimize {
            let reverse_restore = transition_active_for_target
                && active_transition_direction == DockWindowTransitionDirection::Restore;
            // SAFETY: the target was validated.
            let should_minimize = !unsafe { IsIconic(target) }.as_bool() || reverse_restore;
            let mut transition_started = false;
            if should_minimize {
                if let (Some(transition), Some(anchor)) = (
                    self.dock_window_transition.as_mut(),
                    pressed_anchor_screen.as_ref(),
                ) {
                    transition_started = transition.start_minimize(
                        target,
                        *anchor,
                        minimize_capture_policy,
                        transition_keep_below_window,
                    );
                }
            }
            if should_minimize
                && minimize_capture_policy
                    == DockWindowTransitionCapturePolicy::LiveThumbnailOnly
                && !transition_started
            {
                return false;
            }
            if should_minimize {
                self.cancel_dock_window_activation_observation(target);
                request_dock_window_minimize(target);
            }
            if let Some(found) = self.dock_running_windows.get_mut(&key) {
                found.minimized = true;
                found.foreground = false;
            }
        } else {
            // SAFETY: the target was validated.
            let minimized_now = unsafe { IsIconic(target) }.as_bool();
            let reverse_minimize = transition_active_for_target
                && active_transition_direction == DockWindowTransitionDirection::Minimize;
            let app_ptr = self.self_ptr.get();
            let mut restore_started = false;
            if action == DockClickAction::Restore
                && (minimized_now || reverse_minimize)
                && pressed_anchor_screen.is_some()
                && !app_ptr.is_null()
            {
                if let (Some(transition), Some(anchor)) = (
                    self.dock_window_transition.as_mut(),
                    pressed_anchor_screen.as_ref(),
                ) {
                    restore_started = transition.start_restore(
                        target,
                        *anchor,
                        Some(Box::new(move |restore_target, phase| {
                            // SAFETY: `self_ptr` is set once after boxing and
                            // never moves.
                            let app = unsafe { &mut *app_ptr };
                            app.handle_dock_window_restore_transition(
                                restore_target,
                                phase,
                            );
                        })),
                        transition_keep_below_window,
                    );
                }
            }
            if restore_started {
                self.invalidate_dock_rects(false);
                return true;
            }
            let outcome = self.request_dock_window_activation(target, minimized_now);
            if let Some(found) = self.dock_running_windows.get_mut(&key) {
                found.minimized = !outcome.restored;
                found.foreground = outcome.foreground;
            }
        }

        self.invalidate_dock_rects(false);
        true
    }

    /// Legacy `ActivateOrToggleDockWindow`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn activate_or_toggle_dock_window(
        &mut self,
        window: HWND,
        pressed_action: Option<DockClickAction>,
        pressed_target: HWND,
        pressed_anchor_screen: Option<RECT>,
        minimize_capture_policy: DockWindowTransitionCapturePolicy,
    ) -> bool {
        self.dismiss_dock_window_preview_until_leave();
        let requested_target = if window_valid(pressed_target) {
            pressed_target
        } else {
            window
        };
        if !window_valid(requested_target) {
            return false;
        }
        if should_suppress_dock_window_command(
            self.is_dock_window_close_pending(requested_target),
        ) {
            return true;
        }
        // SAFETY: plain ancestor query.
        let mut target = unsafe { GetAncestor(requested_target, GA_ROOT) };
        if target.0.is_null() {
            target = requested_target;
        }
        if let Some(transition) = self.dock_window_transition.as_mut() {
            if transition.is_active() && !transition.is_active_for(target) {
                transition.cancel();
            }
        }

        // SAFETY: the target was validated.
        let minimized = unsafe { IsIconic(target) }.as_bool();
        let mut action = pressed_action.unwrap_or(DockClickAction::None);
        if action == DockClickAction::None {
            let foreground = self.resolve_dock_semantic_foreground_window();
            action = resolve_dock_click_action(
                true,
                minimized,
                dock_windows_share_application_identity(target, foreground),
            );
        }
        let (transition_active_for_target, active_transition_direction) =
            self.dock_window_transition.as_ref().map_or(
                (false, DockWindowTransitionDirection::Minimize),
                |transition| {
                    if transition.is_active_for(target) {
                        (true, transition.direction())
                    } else {
                        (false, DockWindowTransitionDirection::Minimize)
                    }
                },
            );
        if transition_active_for_target {
            action = if active_transition_direction == DockWindowTransitionDirection::Minimize {
                DockClickAction::Restore
            } else {
                DockClickAction::Minimize
            };
        }
        let transition_keep_below_window = if self.floating_dock_visible
            && !self.floating_dock_hwnd.0.is_null()
            && unsafe { IsWindowVisible(self.floating_dock_hwnd) }.as_bool()
        {
            Some(self.floating_dock_hwnd)
        } else {
            None
        };
        let now_minimized: bool;
        let now_foreground: bool;
        if action == DockClickAction::Minimize {
            let reverse_restore = transition_active_for_target
                && active_transition_direction == DockWindowTransitionDirection::Restore;
            let should_minimize = !minimized || reverse_restore;
            let mut transition_started = false;
            if should_minimize {
                if let (Some(transition), Some(anchor)) = (
                    self.dock_window_transition.as_mut(),
                    pressed_anchor_screen.as_ref(),
                ) {
                    transition_started = transition.start_minimize(
                        target,
                        *anchor,
                        minimize_capture_policy,
                        transition_keep_below_window,
                    );
                }
            }
            if should_minimize
                && minimize_capture_policy
                    == DockWindowTransitionCapturePolicy::LiveThumbnailOnly
                && !transition_started
            {
                return false;
            }
            if should_minimize {
                self.cancel_dock_window_activation_observation(target);
                request_dock_window_minimize(target);
            }
            now_minimized = true;
            now_foreground = false;
        } else {
            let reverse_minimize = transition_active_for_target
                && active_transition_direction == DockWindowTransitionDirection::Minimize;
            let animate_restore = should_animate_dock_window_restore(
                minimized || reverse_minimize,
                self.dock_window_transition.is_some(),
                pressed_anchor_screen.is_some(),
            );
            let app_ptr = self.self_ptr.get();
            let mut restore_started = false;
            if action == DockClickAction::Restore && animate_restore && !app_ptr.is_null() {
                if let (Some(transition), Some(anchor)) = (
                    self.dock_window_transition.as_mut(),
                    pressed_anchor_screen.as_ref(),
                ) {
                    restore_started = transition.start_restore(
                        target,
                        *anchor,
                        Some(Box::new(move |restore_target, phase| {
                            // SAFETY: `self_ptr` is set once after boxing and
                            // never moves.
                            let app = unsafe { &mut *app_ptr };
                            app.handle_dock_window_restore_transition(
                                restore_target,
                                phase,
                            );
                        })),
                        transition_keep_below_window,
                    );
                }
            }
            if restore_started {
                self.invalidate_dock_rects(false);
                return true;
            }
            let outcome = self.request_dock_window_activation(target, minimized);
            now_minimized = !outcome.restored;
            now_foreground = outcome.foreground;
        }

        let mut matching_apps = Vec::with_capacity(self.dock_unpinned_running_apps.len());
        for (index, app) in self.dock_unpinned_running_apps.iter().enumerate() {
            let matches_target = dock_windows_share_application_identity(app.window, target);
            matching_apps.push((index, matches_target));
        }
        for (index, matches_target) in matching_apps {
            let app = &mut self.dock_unpinned_running_apps[index];
            if now_foreground {
                app.foreground = matches_target;
            }
            if matches_target {
                app.minimized = now_minimized;
                app.foreground = now_foreground;
            }
        }
        self.invalidate_dock_rects(false);
        true
    }

    /// Legacy `ActivateDockWindowFromPreviewAnimated`.
    pub(crate) fn activate_dock_window_from_preview_animated(&mut self, window: HWND) {
        if !window_valid(window) {
            return;
        }
        // Reuse the exact Dock-icon command path: restoring plays the
        // icon-to-window transition, activating moves the window to the
        // foreground and clicking a foreground window minimizes it back into
        // the Dock. The preview keeps the icon anchor fresh while visible;
        // read it before the dismissal inside the command path clears it.
        //
        // Unlike a Dock icon, a preview card targets one concrete window, so
        // the action must be resolved per-window: a background card of a
        // multi-window app must activate its window instead of being read as
        // app-foreground and minimized.
        // SAFETY: plain ancestor query.
        let mut target = unsafe { GetAncestor(window, GA_ROOT) };
        if target.0.is_null() {
            target = window;
        }
        let foreground = self.resolve_dock_semantic_foreground_window() == target;
        // SAFETY: the target was validated.
        let action = resolve_dock_window_preview_click_action(
            unsafe { IsIconic(target) }.as_bool(),
            foreground,
        );
        // Mirror the Dock-icon command path: minimize first tries a target-only
        // DWM thumbnail while keeping the floating layer visible, and closes it
        // only when that path is unavailable. Restore and plain foreground
        // activation deliberately keep it visible. Closing the host dismisses
        // the preview and clears the stored anchor, so read the anchor first.
        let anchor = self.dock_window_preview_anchor_screen;
        let requires_floating_dock_close =
            requires_floating_dock_minimize_capture_isolation(self.floating_dock_visible, action);
        if requires_floating_dock_close
            && !self.floating_dock_close_pending
            && execute_dock_preview_command(
                self,
                window,
                action,
                anchor,
                DockWindowTransitionCapturePolicy::LiveThumbnailOnly,
            )
        {
            return;
        }
        if requires_floating_dock_close || self.floating_dock_close_pending {
            unsafe { self.close_floating_dock_then(
                Some(Box::new(move |app: &mut DesktopApp| {
                    execute_dock_preview_command(
                        app,
                        window,
                        action,
                        anchor,
                        DockWindowTransitionCapturePolicy::SnapshotPreferred,
                    );
                })),
                true,
                FloatingDockCloseFocusPolicy::PreserveCurrent,
            ) };
            return;
        }
        execute_dock_preview_command(
            self,
            window,
            action,
            anchor,
            DockWindowTransitionCapturePolicy::SnapshotPreferred,
        );
    }

    /// Legacy `ActivateDockWindowFromPreview`.
    pub(crate) fn activate_dock_window_from_preview(&mut self, window: HWND) {
        if !window_valid(window) {
            return;
        }
        // SAFETY: plain ancestor query.
        let mut target = unsafe { GetAncestor(window, GA_ROOT) };
        if target.0.is_null() {
            target = window;
        }
        // SAFETY: the target was validated.
        let restoring = unsafe { IsIconic(target) }.as_bool();
        if self.floating_dock_close_pending {
            unsafe { self.close_floating_dock_then(
                Some(Box::new(move |app: &mut DesktopApp| {
                    app.activate_dock_window_from_preview(window);
                })),
                true,
                FloatingDockCloseFocusPolicy::PreserveCurrent,
            ) };
            return;
        }
        self.dismiss_dock_window_preview_until_leave();
        if should_suppress_dock_window_command(self.is_dock_window_close_pending(window)) {
            return;
        }

        let outcome = self.request_dock_window_activation(target, restoring);
        self.update_dock_window_activation_state(target, outcome.restored, outcome.foreground);
    }

    /// Legacy `HandleDockWindowRestoreTransition`.
    pub(crate) fn handle_dock_window_restore_transition(
        &mut self,
        window: HWND,
        phase: DockWindowRestoreTransitionPhase,
    ) {
        if !window_valid(window) {
            return;
        }
        // SAFETY: plain ancestor query.
        let mut target = unsafe { GetAncestor(window, GA_ROOT) };
        if target.0.is_null() {
            target = window;
        }

        if phase == DockWindowRestoreTransitionPhase::FallbackWithoutAnimation {
            self.activate_dock_window_from_preview(target);
            return;
        }
        if phase == DockWindowRestoreTransitionPhase::RequestRestore {
            if !should_suppress_dock_window_command(
                self.is_dock_window_close_pending(target),
            ) {
                // Only submit the maximized/normal restore here. The
                // transition keeps its final snapshot visible while the target
                // processes the request, so the UI thread never waits inside
                // the animation end frame and no second restore can alter the
                // placement.
                let outcome = self.request_dock_window_activation(target, true);
                self.update_dock_window_activation_state(
                    target,
                    outcome.restored,
                    outcome.foreground,
                );
            }
            return;
        }

        let outcome = self.activate_dock_window_after_show(target, true);
        self.update_dock_window_activation_state(target, outcome.restored, outcome.foreground);
        self.update_dock_window_activation_observation(target, &outcome);
    }

    /// Legacy `UpdateDockWindowActivationState`.
    pub(crate) fn update_dock_window_activation_state(
        &mut self,
        target: HWND,
        restored: bool,
        foreground: bool,
    ) {
        if !window_valid(target) {
            return;
        }
        for state in self.dock_running_windows.values_mut() {
            if !window_valid(state.window) {
                continue;
            }
            let matches_target = state.window == target
                || dock_windows_share_application_identity(state.window, target);
            if foreground {
                state.foreground = matches_target;
            } else if matches_target {
                state.foreground = false;
            }
            if matches_target {
                state.window = target;
                state.running = true;
                state.minimized = !restored;
            }
        }
        for app in &mut self.dock_unpinned_running_apps {
            if !window_valid(app.window) {
                continue;
            }
            let matches_target =
                app.window == target || dock_windows_share_application_identity(app.window, target);
            if foreground {
                app.foreground = matches_target;
            } else if matches_target {
                app.foreground = false;
            }
            if matches_target {
                app.window = target;
                app.minimized = !restored;
            }
        }
        self.invalidate_dock_rects(false);
    }
}
