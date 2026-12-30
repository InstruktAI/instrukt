//! All CLI integration scenarios, linked once with shared boundary fixtures.
#![allow(
    clippy::disallowed_methods,
    reason = "scenarios build their fixtures directly; the binary under test writes through the fence"
)]
mod common;
mod fixtures;

#[path = "cases/agent-entrypoints.rs"]
mod agent_entrypoints;
#[path = "cases/agent-selection.rs"]
mod agent_selection;
#[path = "cases/anomaly-notification.rs"]
mod anomaly_notification;
#[path = "cases/approvals.rs"]
mod approvals;
#[path = "cases/attributed-commit.rs"]
mod attributed_commit;
#[path = "cases/binding-reservation.rs"]
mod binding_reservation;
#[path = "cases/blast-radius.rs"]
mod blast_radius;
#[path = "cases/build-computers.rs"]
mod build_computers;
#[path = "cases/channel-agent.rs"]
mod channel_agent;
#[path = "cases/company-guest-applications.rs"]
mod company_guest_applications;
#[path = "cases/company-guests.rs"]
mod company_guests;
#[path = "cases/company-homes.rs"]
mod company_homes;
#[path = "cases/company-plugin.rs"]
mod company_plugin;
#[path = "cases/compressed-units.rs"]
mod compressed_units;
#[path = "cases/computer-fleet-compatibility.rs"]
mod computer_fleet_compatibility;
#[path = "cases/configuration-editing.rs"]
mod configuration_editing;
#[path = "cases/connector-parity.rs"]
mod connector_parity;
#[path = "cases/contributor-pull-requests.rs"]
mod contributor_pull_requests;
#[path = "cases/conversations.rs"]
mod conversations;
#[path = "cases/customer-channels.rs"]
mod customer_channels;
#[path = "cases/delivery-cycle.rs"]
mod delivery_cycle;
#[path = "cases/dependencies-and-holds.rs"]
mod dependencies_and_holds;
#[path = "cases/docs-repositories.rs"]
mod docs_repositories;
#[path = "cases/domain-plugin.rs"]
mod domain_plugin;
#[path = "cases/editor-schemas.rs"]
mod editor_schemas;
#[path = "cases/eval-query.rs"]
mod eval_query;
#[path = "cases/eval-report.rs"]
mod eval_report;
#[path = "cases/event-activation.rs"]
mod event_activation;
#[path = "cases/event-consumers.rs"]
mod event_consumers;
#[path = "cases/event-discovery.rs"]
mod event_discovery;
#[path = "cases/event-transport.rs"]
mod event_transport;
#[path = "cases/fleet-attention.rs"]
mod fleet_attention;
#[path = "cases/github-apps.rs"]
mod github_apps;
#[path = "cases/github-record.rs"]
mod github_record;
#[path = "cases/github-webhook-normalization.rs"]
mod github_webhook_normalization;
#[path = "cases/governed-activity.rs"]
mod governed_activity;
#[path = "cases/graph-engine.rs"]
mod graph_engine;
#[path = "cases/graph-generation.rs"]
mod graph_generation;
#[path = "cases/graph-navigation.rs"]
mod graph_navigation;
#[path = "cases/harness.rs"]
mod harness;
#[path = "cases/helpdesk.rs"]
mod helpdesk;
#[path = "cases/history.rs"]
mod history;
#[path = "cases/home-backup.rs"]
mod home_backup;
#[path = "cases/hook-sections.rs"]
mod hook_sections;
#[path = "cases/host-resource-admission.rs"]
mod host_resource_admission;
#[path = "cases/inbound-webhook-endpoint-framework.rs"]
mod inbound_webhook_endpoint_framework;
#[path = "cases/inspection-status.rs"]
mod inspection_status;
#[path = "cases/integration-gate.rs"]
mod integration_gate;
#[path = "cases/interpolation.rs"]
mod interpolation;
#[path = "cases/irreversible-work-sign-off.rs"]
mod irreversible_work_sign_off;
#[path = "cases/known-issue-suppression.rs"]
mod known_issue_suppression;
#[path = "cases/layered-configuration.rs"]
mod layered_configuration;
#[path = "cases/living-workspaces.rs"]
mod living_workspaces;
#[path = "cases/logging.rs"]
mod logging;
#[path = "cases/mail-arrival-events.rs"]
mod mail_arrival_events;
#[path = "cases/maintenance-attention.rs"]
mod maintenance_attention;
#[path = "cases/mcp-access.rs"]
mod mcp_access;
#[path = "cases/message-attachments.rs"]
mod message_attachments;
#[path = "cases/module-installation.rs"]
mod module_installation;
#[path = "cases/outbound-tunnel-ingress.rs"]
mod outbound_tunnel_ingress;
#[path = "cases/outside-calls.rs"]
mod outside_calls;
#[path = "cases/owned-files.rs"]
mod owned_files;
#[path = "cases/pending-documentation.rs"]
mod pending_documentation;
#[path = "cases/preparation.rs"]
mod preparation;
#[path = "cases/procedure-event-delivery.rs"]
mod procedure_event_delivery;
#[path = "cases/procedure-standing-agent.rs"]
mod procedure_standing_agent;
#[path = "cases/procedure-subscription-routing.rs"]
mod procedure_subscription_routing;
#[path = "cases/product-feedback.rs"]
mod product_feedback;
#[path = "cases/progressive-retrieval.rs"]
mod progressive_retrieval;
#[path = "cases/project-initialization.rs"]
mod project_initialization;
#[path = "cases/project-publication.rs"]
mod project_publication;
#[path = "cases/pull-request-review.rs"]
mod pull_request_review;
#[path = "cases/release-installer.rs"]
mod release_installer;
#[path = "cases/release-platform-docs.rs"]
mod release_platform_docs;
#[path = "cases/review-conversation.rs"]
mod review_conversation;
#[path = "cases/roles-and-capabilities.rs"]
mod roles_and_capabilities;
#[path = "cases/runner-readiness.rs"]
mod runner_readiness;
#[path = "cases/runtime-activity.rs"]
mod runtime_activity;
#[path = "cases/screening.rs"]
mod screening;
#[path = "cases/self-update.rs"]
mod self_update;
#[path = "cases/session-continuity.rs"]
mod session_continuity;
#[path = "cases/single-ingress-webhook-termination.rs"]
mod single_ingress_webhook_termination;
#[path = "cases/slack-connector.rs"]
mod slack_connector;
#[path = "cases/snippet-schema.rs"]
mod snippet_schema;
#[path = "cases/snippet-validation.rs"]
mod snippet_validation;
#[path = "cases/state-database.rs"]
mod state_database;
#[path = "cases/task-timing.rs"]
mod task_timing;
#[path = "cases/teams-conversations.rs"]
mod teams_conversations;
#[path = "cases/telegram-conversations.rs"]
mod telegram_conversations;
#[path = "cases/thread-retention.rs"]
mod thread_retention;
#[path = "cases/todos.rs"]
mod todos;
#[path = "cases/use-case-coverage.rs"]
mod use_case_coverage;
#[path = "cases/use-case-trace.rs"]
mod use_case_trace;
#[path = "cases/work-dispatch.rs"]
mod work_dispatch;
#[path = "cases/workflow-definition.rs"]
mod workflow_definition;
#[path = "cases/worktree-reclamation.rs"]
mod worktree_reclamation;
#[path = "cases/worktree-submission.rs"]
mod worktree_submission;

#[cfg(feature = "t3-contract")]
#[path = "cases/t3-contract.rs"]
mod t3_contract;
