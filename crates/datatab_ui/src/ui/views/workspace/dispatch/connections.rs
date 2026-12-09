use super::*;

impl Workspace {
    pub(super) fn dispatch_connections(
        &mut self,
        cmd: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        match cmd {
            Command::OpenConnectionManager => {
                self.open_connection_manager(cx);
                Some(true)
            }
            Command::ExportConnections => {
                // Export is now per-connection: it is initiated from a
                // connection's three-dots menu, which carries the profile id.
                datatab_ui_base::toast::Toast::info(datatab_i18n::t!(
                    "connections.toast.export_from_menu"
                ))
                .body(datatab_i18n::t!("connections.toast.export_from_menu_body"))
                .push(cx);
                Some(true)
            }
            Command::Disconnect => {
                // In the sidebar the key acts on the selected row's
                // connection. Rows that name none, and connections that are
                // not live, do nothing rather than falling back to the active
                // connection. Everywhere else the command keeps its target.
                if self.focus_target == FocusTarget::Sidebar {
                    self.sidebar
                        .update(cx, |sidebar, cx| sidebar.disconnect_selected_connection(cx));
                } else {
                    self.disconnect_active(window, cx);
                }
                Some(true)
            }
            Command::RefreshSchema => {
                self.refresh_document_or_schema(window, cx);
                Some(true)
            }
            _ => None,
        }
    }

    /// Refreshes the active document when the document area has focus and the
    /// document implements a refresh; otherwise reloads the active
    /// connection's schema.
    ///
    /// In the sidebar the key runs the selected row's Refresh menu action
    /// (the object, database or connection it names); rows without one, and
    /// the background-tasks panel, keep the connection-schema refresh.
    fn refresh_document_or_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_target == FocusTarget::Sidebar {
            let handled = self.sidebar.update(cx, |sidebar, cx| {
                sidebar.run_selected_menu_shortcut(Command::RefreshSchema, cx)
            });

            if handled {
                return;
            }
        }

        if self.focus_target == FocusTarget::Document {
            let handled = self.tab_manager.update(cx, |manager, cx| {
                manager.dispatch_active(Command::RefreshSchema, window, cx)
            });

            if handled {
                return;
            }
        }

        self.refresh_schema(window, cx);
    }
}

#[cfg(test)]
mod sidebar_disconnect_tests {
    use crate::keymap::{Command, CommandDispatcher};
    use crate::ui::views::workspace::{FocusTarget, Workspace};
    use datatab_core::{
        Connection, ConnectionProfile, DatabaseCategory, DbConfig, DbError, DbKind, DriverMetadata,
        DriverMetadataBuilder, QueryHandle, QueryLanguage, QueryRequest, QueryResult,
        SchemaLoadingStrategy, SchemaSnapshot, SqlDialect, WritePrivilege,
    };
    use datatab_ui_base::AppStateEntity;
    use datatab_ui_base::app_state_entity::AppStateChanged;
    use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::Arc;
    use uuid::Uuid;

    /// A connection that answers nothing; the sidebar only needs it to be
    /// present in the live map.
    struct FakeConnection {
        metadata: DriverMetadata,
    }

    impl FakeConnection {
        fn new() -> Self {
            Self {
                metadata: DriverMetadataBuilder::new(
                    "fake",
                    "Fake",
                    DatabaseCategory::Relational,
                    QueryLanguage::Sql,
                )
                .build(),
            }
        }
    }

    impl Connection for FakeConnection {
        fn metadata(&self) -> &DriverMetadata {
            &self.metadata
        }

        fn ping(&self) -> Result<(), DbError> {
            Ok(())
        }

        fn close(&mut self) -> Result<(), DbError> {
            Ok(())
        }

        fn execute(&self, _request: &QueryRequest) -> Result<QueryResult, DbError> {
            Err(DbError::NotSupported("fake connection".to_string()))
        }

        fn cancel(&self, _handle: &QueryHandle) -> Result<(), DbError> {
            Ok(())
        }

        fn schema(&self) -> Result<SchemaSnapshot, DbError> {
            Ok(SchemaSnapshot::default())
        }

        fn kind(&self) -> DbKind {
            DbKind::SQLite
        }

        fn schema_loading_strategy(&self) -> SchemaLoadingStrategy {
            SchemaLoadingStrategy::SingleDatabase
        }

        fn dialect(&self) -> &dyn SqlDialect {
            &datatab_core::DefaultSqlDialect
        }
    }

    fn new_test_workspace(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Workspace>,
        Entity<AppStateEntity>,
        &mut VisualTestContext,
    ) {
        cx.update(gpui_component::init);
        cx.update(datatab_components::theme::init);
        cx.update(datatab_ui_base::keymap::init_keymap);

        let app_state: Entity<AppStateEntity> = cx.update(|cx| {
            cx.new(|_| {
                let runtime = datatab_storage::bootstrap::StorageRuntime::in_memory()
                    .expect("in-memory storage");
                AppStateEntity::new_with_storage_runtime(runtime).expect("test storage setup")
            })
        });

        let holder: Rc<RefCell<Option<Entity<Workspace>>>> = Rc::new(RefCell::new(None));
        let workspace_ref = holder.clone();
        let app_state_for_window = app_state.clone();

        let (_, window) = cx.add_window_view(|window, cx| {
            let workspace = cx.new(|cx| Workspace::new(app_state_for_window, window, cx));
            workspace_ref.replace(Some(workspace.clone()));
            gpui_component::Root::new(workspace, window, cx)
        });

        let workspace = holder
            .borrow()
            .clone()
            .expect("workspace should be created");

        (workspace, app_state, window)
    }

    fn add_and_connect(
        window: &mut VisualTestContext,
        app_state: &Entity<AppStateEntity>,
        name: &str,
    ) -> Uuid {
        let profile = ConnectionProfile::new(
            name,
            DbConfig::SQLite {
                path: PathBuf::from(":memory:"),
                connection_id: None,
            },
        );
        let profile_id = profile.id;

        window.update(|window, cx| {
            app_state.update(cx, |state, cx| {
                state.add_profile_in_folder(profile.clone(), None);
                state.apply_connect_profile(
                    profile,
                    Arc::new(FakeConnection::new()),
                    None,
                    None,
                    false,
                    WritePrivilege::Unknown,
                );
                cx.emit(AppStateChanged);
            });
            window.refresh();
        });
        window.run_until_parked();

        profile_id
    }

    fn is_connected(
        window: &mut VisualTestContext,
        app_state: &Entity<AppStateEntity>,
        profile_id: Uuid,
    ) -> bool {
        window.update(|_, cx| app_state.read(cx).connections().contains_key(&profile_id))
    }

    /// `d` in the sidebar disconnects the connection of the selected row; the
    /// active connection is only the fallback outside the sidebar.
    #[gpui::test]
    fn d_disconnects_the_selected_connection_not_the_active_one(cx: &mut TestAppContext) {
        let (workspace, app_state, window) = new_test_workspace(cx);
        let alpha = add_and_connect(window, &app_state, "alpha");
        let beta = add_and_connect(window, &app_state, "beta");
        let gamma = add_and_connect(window, &app_state, "gamma");

        window.update(|_, cx| {
            app_state.update(cx, |state, _| state.set_active_connection(beta));
        });

        let sidebar = window.update(|_, cx| workspace.read(cx).sidebar.clone());
        let disconnect_selected = |window: &mut VisualTestContext, select_last: bool| {
            window.update(|window, cx| {
                sidebar.update(cx, |sidebar, cx| {
                    sidebar.set_connections_focused(true, cx);
                    if select_last {
                        sidebar.select_last(cx);
                    } else {
                        sidebar.select_first(cx);
                    }
                });
                workspace.update(cx, |workspace, cx| {
                    workspace.set_focus(FocusTarget::Sidebar, window, cx);
                    workspace.dispatch(Command::Disconnect, window, cx);
                });
            });
            window.run_until_parked();
        };

        disconnect_selected(window, false);

        assert!(
            !is_connected(window, &app_state, alpha),
            "the selected first row's connection must disconnect"
        );
        assert!(
            is_connected(window, &app_state, beta),
            "the active connection must keep running"
        );
        assert!(is_connected(window, &app_state, gamma));

        disconnect_selected(window, true);

        assert!(
            !is_connected(window, &app_state, gamma),
            "the selected last row's connection must disconnect"
        );
        assert!(
            is_connected(window, &app_state, beta),
            "the active connection must still keep running"
        );
    }
}
