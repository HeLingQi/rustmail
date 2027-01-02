export interface PublicUser {
  id: string
  username: string
  display_name: string
  email: string | null
  oauth_subject: string | null
  role: 'admin' | 'member'
  disabled: boolean
  created_at: number
}

export interface Account {
  id: string
  name: string
  email: string
  protocol: string
  unread_count: number
  total_count: number
  enabled: boolean
}

export interface AccountConfig {
  protocol: 'imap' | 'pop3'
  imap_host: string
  imap_port: number
  imap_tls: 'implicit_tls' | 'start_tls' | 'plain'
  pop3_host: string
  pop3_port: number
  pop3_tls: 'implicit_tls' | 'start_tls' | 'plain'
  smtp_host: string
  smtp_port: number
  smtp_tls: 'implicit_tls' | 'start_tls' | 'plain'
  username: string
  auth_mode: 'password' | 'oauth2'
  keep_on_server: boolean
  oauth_provider: string | null
  oauth_client_id: string | null
}

export interface PresetAuthGuide {
  steps: string[]
  help_url: string
  help_label: string
}

export interface ProviderPreset {
  id: string
  label: string
  domains: string[]
  imap_host: string
  imap_port: number
  imap_tls: 'implicit_tls' | 'start_tls'
  pop3_host: string
  pop3_port: number
  pop3_tls: 'implicit_tls' | 'start_tls'
  smtp_host: string
  smtp_port: number
  smtp_tls: 'implicit_tls' | 'start_tls'
  auth_mode: 'password' | 'oauth2'
  guide_steps: string[]
  help_url: string
  auth_guides?: {
    password?: PresetAuthGuide | null
    oauth2?: PresetAuthGuide | null
  }
}

export interface SharedOAuthAvailability {
  outlook: boolean
  gmail: boolean
}

export interface DiscoverAccountResponse {
  detected_by: 'domain' | 'mx' | 'heuristic'
  mx_host: string | null
  preset: ProviderPreset | null
  suggested_name: string
  config: AccountConfig
}

export interface Folder {
  id: string
  account_id: string
  name: string
  role: 'inbox' | 'outbox' | 'sent' | 'drafts' | 'trash' | 'spam' | 'custom'
  remote_name: string | null
  sort_order: number
  unread_count: number
  total_count: number
}

export interface Tag {
  id: string
  name: string
  color: string
}

export interface TrackEvent {
  id: string
  track_id: string
  kind: 'sent' | 'opened' | 'clicked' | 'replied' | 'bounced'
  occurred_at: number
  ip: string | null
  location: string | null
  user_agent: string | null
  detail: string | null
  is_privacy_proxy: boolean
}

export type TrackStatusBadge = 'none' | 'sent' | 'opened' | 'clicked' | 'replied' | 'bounced'

export interface MessageSummary {
  id: string
  account_id: string
  folder_id: string
  message_id: string
  thread_id: string
  from_name: string
  from_addr: string
  to_addrs: string[]
  subject: string
  snippet: string
  sent_at: number
  size_bytes: number
  is_read: boolean
  is_flagged: boolean
  has_attachments: boolean
  tags: Tag[]
  track_status: TrackStatusBadge
}

export interface AttachmentMeta {
  id: string
  message_id: string
  filename: string
  content_type: string
  size_bytes: number
  blob_hash: string
  content_id: string | null
  is_inline: boolean
}

export interface MessageDetail {
  summary: MessageSummary
  cc_addrs: string[]
  text_body: string
  html_body: string | null
  raw_blob_hash: string | null
  attachments: AttachmentMeta[]
  track_events: TrackEvent[]
}

export interface MessageDetailResponse {
  detail: MessageDetail
  sanitized_html: string | null
  blocked_remote_images: number
  is_complex_edm: boolean
  correspondence: MessageSummary[]
  thread_messages: MessageSummary[]
}

export interface AttachmentListItem {
  meta: AttachmentMeta
  subject: string
  from_name: string
  sent_at: number
}

export interface SavedSearch {
  id: string
  name: string
  kind: 'TodayUnread' | 'UnrepliedThreeDays' | { Custom: string }
  query: string
  sort_order: number
}

export interface Signature {
  id: string
  account_id: string | null
  name: string
  html_body: string
  is_default: boolean
}

export interface MailTemplate {
  id: string
  name: string
  subject: string
  html_body: string
}

export interface ContactGroup {
  id: string
  name: string
}

export interface Contact {
  id: string
  name: string
  email: string
  company: string | null
  group_id: string | null
}

export interface ContactNote {
  id: string
  contact_id: string
  content: string
  created_at: number
}

export interface MailRule {
  id: string
  name: string
  account_id: string | null
  mode: 'all' | 'any'
  conditions: { field: string; op: string; value: string }[]
  actions: (string | { move_to_folder: string } | { add_tag: string })[]
  enabled: boolean
  priority: number
}

export interface CampaignStats {
  total: number
  pending: number
  sending: number
  sent: number
  retry_scheduled: number
  failed: number
  skipped: number
}

export interface Campaign {
  id: string
  account_id: string
  name: string
  mode: 'individual' | 'precision_dispatch'
  status: 'draft' | 'queued' | 'running' | 'paused' | 'completed' | 'failed' | 'aborted'
  config: {
    subject_template: string
    html_template: string
    text_template: string
    sender_account_ids: string[]
    column_mapping: Record<string, string>
    attachment_column: string | null
    enable_tracking: boolean
  }
  created_at: number
  stats: CampaignStats
}

export interface CampaignRecipient {
  id: string
  campaign_id: string
  email: string
  vars: Record<string, string>
  status: string
  attempts: number
  last_error: string | null
  sent_at: number | null
}

export interface ScheduledSend {
  id: string
  account_id: string
  outbox_msg_id: string
  draft: {
    subject: string
    to_addrs: [string, string][]
    text_body: string
  }
  enable_tracking: boolean
  send_at: number
  status: string
  last_error: string | null
  created_at: number
}

export interface PendingAiApproval {
  id: string
  client_name: string
  account_id: string | null
  draft: {
    to_addrs: [string, string][]
    cc_addrs?: [string, string][]
    in_reply_to?: string | null
    attachments?: { filename: string }[]
    subject: string
    text_body: string
    html_body?: string | null
  }
  sanitized_html_body?: string | null
  reason: string | null
  status: 'pending' | 'approved' | 'rejected' | 'sent' | 'failed'
  created_at: number
  resolved_at: number | null
}

export interface AiAuditLog {
  id: string
  client_name: string
  tool_name: string
  payload_json: string
  result_summary: string
  created_at: number
}
