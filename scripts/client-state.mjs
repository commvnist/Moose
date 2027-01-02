// Pins every field of the saved-state snapshot in client.proto, plus the
// message types and enum values it imports from the other proto files that its
// saved fields reach.
//
// ClientState and the messages nested in it are the saved format shared by
// every client engine module. New module state belongs in the module that owns
// it, saved in its own message (or field of the module's private state), not
// added to this large shared object. A new field in any of these messages —
// including `map<...>` fields and fields with `[options]` — fails here until
// the author either keeps the state in its owning module or deliberately
// updates PINNED for a compatible saved-state change and explains why it
// belongs here. Imported message shapes and enum values are pinned too, so a
// saved nested value cannot change through another proto file silently.
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const PROTO_DIR = fileURLToPath(new URL("../crates/proto/proto/moose/v1/", import.meta.url));
const CLIENT_PROTO = resolve(PROTO_DIR, "client.proto");

/// Every saved-state message in client.proto: field number and
/// "label type name", sorted by field number. Keep sorted by message name and
/// field number. Changing one is a saved-state compatibility change and must
/// be deliberate.
const PINNED = {
  "AwayAnswer": [
    [1, "singular uint64 channel"],
    [2, "singular uint64 since"],
    [3, "singular bool send"],
    [4, "singular uint64 at"],
  ],
  "BehindKey": [
    [1, "singular bytes member_key"],
    [2, "singular bool uncounted"],
    [3, "repeated bytes before"],
    [4, "repeated bytes others"],
    [5, "singular bool late"],
    [6, "singular bool more"],
    [7, "repeated bytes lost"],
  ],
  "CarriedChannel": [
    [1, "singular uint64 channel"],
    [2, "singular uint64 channel_start"],
    [3, "singular uint64 group_start"],
    [4, "repeated EpochKey epoch_keys"],
    [91, "repeated HeldKey more_keys"],
    [92, "singular bool keys_checked"],
  ],
  "ChannelGroup": [
    [1, "singular uint64 channel"],
    [2, "repeated EpochKey epoch_keys"],
    [4, "singular bytes sent_commit"],
    [5, "singular bool unordered"],
    [6, "singular bool has_group"],
    [7, "singular uint64 start"],
    [8, "singular bool has_previous"],
    [9, "singular uint64 previous_start"],
    [10, "singular bool inherited"],
    [11, "repeated QueuedText queued"],
    [12, "singular bool left_out"],
    [13, "singular uint64 waited_seconds"],
    [91, "repeated HeldKey more_keys"],
    [92, "singular bool keys_checked"],
  ],
  "ChannelStay": [
    [1, "singular uint64 channel"],
    [2, "repeated StoodUnder stood"],
    [3, "repeated TextAsked asked"],
    [4, "singular uint64 rows_to"],
  ],
  "ClientState": [
    [1, "singular bytes identity_seed"],
    [2, "singular bytes device_seed"],
    [3, "singular Signed document"],
    [4, "singular Signed certificate"],
    [5, "repeated Signed log"],
    [6, "repeated StoreEntry store"],
    [7, "repeated ChannelGroup groups"],
    [8, "singular bytes pinned_root"],
    [9, "singular uint64 space"],
    [10, "singular uint64 replay_from"],
    [11, "repeated SavedGroup saved_groups"],
    [12, "singular bool shared_groups"],
    [13, "singular uint64 names_at"],
    [14, "repeated GroupNames names"],
    [15, "repeated KeptMeasurements measurements"],
    [16, "repeated SentText sent"],
    [30, "repeated bytes names_keys"],
    [31, "repeated bytes member_profiles"],
    [60, "repeated HeardDeletions deletions"],
    [61, "singular bool deletions_kept"],
    [62, "singular bool deletions_whole"],
    [63, "repeated bytes names_key_told"],
    [64, "singular uint64 judges_from"],
    [65, "repeated OpenedAnyway opened_anyway"],
    [66, "singular bool introduced"],
    [67, "singular NamesKeyTelling names_key_telling"],
    [68, "singular uint64 judged_to"],
    [70, "repeated EmptyRows empty_rows"],
    [71, "repeated StatusSeen statuses_seen"],
    [72, "repeated UnansweredChange unanswered"],
    [73, "singular uint64 names_lacked_since_ms"],
    [74, "singular uint64 judged_first"],
    [80, "repeated uint64 changes_landed"],
    [81, "repeated bytes names_keys_from"],
    [90, "repeated OpenedBody opened"],
    [320, "repeated AwayAnswer away_answers"],
    [321, "repeated GroupLeft groups_left"],
    [322, "repeated GroupNoted groups_noted"],
    [323, "repeated ChannelStay channel_stays"],
    [330, "singular Unsettled unsettled"],
    [331, "repeated DeletedByAuthor deleted_lately"],
    [332, "repeated SentBefore sent_before"],
    [333, "singular uint64 times_read_anew"],
    [334, "optional uint64 stay_since"],
    [340, "repeated BehindKey behind_keys"],
    [341, "repeated LastSent last_sent"],
  ],
  "DeletedByAuthor": [
    [1, "singular uint64 channel"],
    [2, "singular Stay stay"],
    [3, "singular uint64 at"],
    [4, "singular bytes message_ref"],
    [5, "singular bytes by"],
    [6, "singular uint64 message_id"],
  ],
  "EarlierWords": [
    [1, "singular uint64 edited_in"],
    [2, "singular Edit words"],
  ],
  "EmptyRows": [
    [1, "singular uint64 channel"],
    [2, "singular uint64 before"],
    [3, "singular uint64 oldest"],
  ],
  "FailoverEnd": [
    [1, "singular uint64 from"],
    [2, "singular uint64 copied"],
  ],
  "GoneMessage": [
    [1, "singular uint64 channel"],
    [2, "singular uint64 id"],
    [3, "singular bytes message_ref"],
    [4, "singular bytes by"],
    [5, "singular bool again"],
    [6, "singular Stay stay"],
    [7, "singular bool held"],
    [8, "singular bool untold"],
  ],
  "GroupBroke": [
    [1, "singular uint64 at_ms"],
    [2, "singular uint64 epoch"],
    [3, "singular bytes by"],
  ],
  "GroupLeft": [
    [1, "singular uint64 group"],
    [2, "singular uint64 epoch"],
    [3, "singular bytes commit_hash"],
  ],
  "GroupNames": [
    [1, "singular uint64 group"],
    [2, "repeated uint64 channels"],
  ],
  "GroupNoted": [
    [1, "singular uint64 group"],
    [2, "repeated GroupBroke broke"],
    [3, "repeated GroupBroke taken"],
    [4, "optional uint64 stood_at"],
    [5, "singular uint64 noted_to"],
    [6, "optional uint64 alone_since"],
    [7, "singular bytes alone_with"],
  ],
  "HeardDeletions": [
    [1, "singular uint64 channel"],
    [2, "singular uint64 up_to"],
    [3, "singular uint64 from"],
  ],
  "HeldKey": [
    [1, "singular uint64 epoch"],
    [2, "singular bytes key"],
    [3, "repeated bytes vouched_by"],
    [4, "singular bool unchecked"],
  ],
  "HubLeft": [
    [1, "singular Stay stay"],
    [2, "singular uint64 from"],
    [3, "singular uint64 signed_at"],
    [4, "singular uint64 copied"],
    [5, "repeated bytes waiting"],
    [6, "singular bool void"],
    [7, "optional uint64 void_copied"],
  ],
  "KeptMeasurements": [
    [1, "singular bytes device"],
    [2, "singular Measurements measurements"],
  ],
  "LastSent": [
    [1, "singular uint64 channel"],
    [2, "singular uint64 at"],
  ],
  "NamesKeyTelling": [
    [1, "singular bytes key_id"],
    [2, "repeated uint64 told"],
    [3, "singular bool newcomers"],
  ],
  "OpenedAnyway": [
    [1, "singular uint64 channel"],
    [2, "singular uint64 at"],
    [3, "repeated bytes people"],
    [4, "repeated uint64 roles"],
  ],
  "OpenedBody": [
    [1, "singular uint64 channel"],
    [2, "singular bytes body_id"],
    [3, "singular uint64 message_id"],
    [4, "singular bytes message_ref"],
    [5, "singular uint64 since"],
    [6, "singular uint64 last"],
  ],
  "QueuedDeletion": [
    [1, "singular uint64 id"],
    [2, "singular bytes message_ref"],
  ],
  "QueuedSince": [
    [1, "singular uint64 channel"],
    [2, "singular QueuedText text"],
    [3, "singular bool done"],
  ],
  "QueuedText": [
    [2, "singular bytes send_id"],
    [4, "singular Content content"],
    [5, "singular uint64 queued_at"],
    [6, "singular bool tried"],
    [7, "singular bool signed"],
    [10, "singular uint64 thread"],
    [11, "singular bytes thread_hash"],
    [13, "singular uint32 disappears_after"],
    [14, "singular uint64 target_time"],
    [15, "repeated bytes attach_secrets"],
    [40, "singular uint64 webhook"],
    [41, "singular uint64 webhook_post"],
    [60, "repeated QueuedDeletion deletes"],
    [61, "singular uint32 signing"],
    [62, "singular Edit edit"],
    [63, "singular uint64 edited_in"],
    [64, "singular uint64 tried_at"],
    [65, "singular bytes set"],
    [66, "singular bool saw_signed"],
  ],
  "SavedGroup": [
    [1, "singular uint64 name"],
    [2, "singular uint64 start"],
    [3, "repeated CarriedChannel channels"],
    [4, "singular bool has_previous"],
    [5, "singular uint64 previous_start"],
    [6, "repeated CarriedChannel previous_channels"],
    [7, "singular bytes sent_commit"],
    [8, "singular bool unordered"],
    [9, "singular uint64 head_sequence"],
    [10, "singular bytes head_hash"],
    [11, "singular uint64 previous_head_sequence"],
    [12, "singular bytes previous_head_hash"],
  ],
  "SentAgain": [
    [1, "singular uint64 channel"],
    [2, "singular uint64 id"],
    [3, "singular bytes send_id"],
    [4, "singular Stay stay"],
  ],
  "SentBefore": [
    [1, "singular uint64 channel"],
    [2, "singular Stay stay"],
    [3, "repeated uint64 ids"],
  ],
  "SentText": [
    [1, "singular string hub"],
    [2, "singular uint64 space"],
    [3, "singular uint64 id"],
    [4, "singular uint64 channel"],
    [5, "singular QueuedText text"],
    [6, "singular uint64 taken_at"],
    [7, "optional uint64 since"],
    [8, "repeated EarlierWords earlier"],
    [9, "singular bool unread"],
  ],
  "SettlingChannel": [
    [1, "singular uint64 channel"],
    [2, "singular bool told"],
    [3, "singular uint64 copied"],
    [4, "singular uint64 newest"],
  ],
  "StatusSeen": [
    [1, "singular bytes member"],
    [2, "singular uint64 changed_at"],
    [3, "singular bytes device"],
  ],
  "Stay": [
    [1, "singular string hub"],
    [2, "singular uint64 space"],
    [3, "singular uint64 since"],
  ],
  "StoodUnder": [
    [1, "singular uint64 epoch"],
    [2, "singular bytes keys"],
    [3, "singular uint64 head"],
    [4, "singular bool alone"],
    [5, "singular bool untold"],
    [6, "singular bytes head_hash"],
  ],
  "StoreEntry": [
    [1, "singular bytes key"],
    [2, "singular bytes value"],
  ],
  "TextAsked": [
    [1, "singular uint64 id"],
    [2, "singular uint32 times"],
    [3, "singular uint64 at"],
    [4, "singular bytes by"],
    [5, "singular uint64 by_at"],
  ],
  "UnansweredChange": [
    [1, "singular Signed entry"],
    [2, "singular CommunityEntry change"],
    [3, "singular bool refused"],
    [4, "singular uint64 made_at"],
    [5, "singular uint64 made_on"],
    [6, "singular bytes made_on_hash"],
    [7, "singular bytes message_ref"],
  ],
  "Unsettled": [
    [1, "repeated HubLeft left"],
    [2, "repeated SettlingChannel channels"],
    [3, "repeated Signed lost"],
    [4, "repeated Signed lost_before"],
    [5, "repeated GoneMessage gone"],
    [6, "repeated GoneMessage to_delete"],
    [7, "repeated SentAgain sent_again"],
    [8, "repeated FailoverEnd ended"],
    [9, "repeated Signed lost_carried"],
    [11, "repeated bytes told"],
    [12, "repeated Signed left_open"],
    [13, "repeated GoneMessage still_there"],
    [14, "repeated Signed for_rights"],
  ],
};

/// Message types from other `.proto` files that fields of the saved-state
/// messages reach, transitively: same shape as PINNED.
const PINNED_IMPORTED = {
  "AddBot": [[1, "singular Signed card"], [2, "repeated ChannelGrant grants"]],
  "Attachment": [
    [1, "singular bytes blob"],
    [2, "singular bytes read_secret"],
    [3, "singular bytes key"],
    [4, "singular string name"],
    [5, "singular string type"],
    [6, "singular uint64 size"],
    [7, "singular uint64 padded_size"],
    [8, "singular uint32 width"],
    [9, "singular uint32 height"],
  ],
  "AutomodRule": [
    [1, "singular string name"],
    [2, "singular Keywords keywords"],
    [3, "singular Links links"],
    [4, "repeated uint64 exempt_roles"],
    [5, "repeated uint64 exempt_channels"],
  ],
  "AutomodRules": [[1, "repeated AutomodRule rules"]],
  "Ban": [[1, "singular bytes member"], [2, "singular string reason"], [3, "singular bool suspend"], [30, "singular bytes sealed_reason"]],
  "BindIdentity": [],
  "ChangeRecovery": [[1, "singular Signed statement"]],
  "ChannelGrant": [[1, "singular uint64 channel"], [2, "singular uint64 permissions"]],
  "Command": [[1, "singular bytes bot"], [2, "singular bytes sealed"]],
  "CommunityEntry": [
    [1, "singular uint64 sequence"],
    [2, "singular bytes previous_hash"],
    [3, "singular bytes author"],
    [4, "singular uint64 created_at"],
    [10, "singular Found found"],
    [11, "singular SetCommunity set_community"],
    [12, "singular CreateCategory create_category"],
    [13, "singular EditCategory edit_category"],
    [14, "singular DeleteCategory delete_category"],
    [15, "singular CreateChannel create_channel"],
    [16, "singular EditChannel edit_channel"],
    [17, "singular DeleteChannel delete_channel"],
    [18, "singular CreateRole create_role"],
    [19, "singular EditRole edit_role"],
    [20, "singular DeleteRole delete_role"],
    [21, "singular MoveRole move_role"],
    [22, "singular SetMemberRoles set_member_roles"],
    [23, "singular SetOverwrite set_overwrite"],
    [24, "singular CreateInvite create_invite"],
    [25, "singular RevokeInvite revoke_invite"],
    [26, "singular Join join"],
    [27, "singular Leave leave"],
    [28, "singular Kick kick"],
    [29, "singular Ban ban"],
    [30, "singular Unban unban"],
    [31, "singular Timeout timeout"],
    [32, "singular SetNickname set_nickname"],
    [33, "singular DeleteMessage delete_message"],
    [34, "singular RotateIdentity rotate_identity"],
    [35, "singular ChangeRecovery change_recovery"],
    [36, "singular UpdateIdentity update_identity"],
    [37, "singular HubMove hub_move"],
    [38, "singular ReplicaSet replica_set"],
    [39, "singular LostBranch lost_branch"],
    [40, "singular TakeOver take_over"],
    [41, "singular BindIdentity bind_identity"],
    [80, "singular AddBot add_bot"],
    [81, "singular EditBot edit_bot"],
    [82, "singular RemoveBot remove_bot"],
    [83, "singular CreateWebhook create_webhook"],
    [84, "singular RotateWebhook rotate_webhook"],
    [85, "singular DeleteWebhook delete_webhook"],
    [90, "singular NamesKeyStep names_key"],
    [91, "singular bytes identity_commitment"],
  ],
  "Content": [
    [1, "singular Text text"],
    [2, "singular KeyringRequest keyring_request"],
    [3, "singular KeyringDelivery keyring_delivery"],
    [4, "singular EntriesRequest entries_request"],
    [5, "singular EntriesDelivery entries_delivery"],
    [6, "singular Measurements measurements"],
    [7, "singular Reaction reaction"],
    [8, "singular Edit edit"],
    [20, "singular PinList pins"],
    [21, "singular KeysTold keys_told"],
    [22, "singular KeysWanted keys_wanted"],
    [23, "singular PostState post_state"],
    [24, "singular PollVote poll_vote"],
  ],
  "CreateCategory": [[1, "singular string name"], [2, "singular int64 position"], [30, "singular bytes sealed_name"]],
  "CreateChannel": [
    [1, "singular ChannelKind kind"],
    [2, "singular string name"],
    [3, "singular uint64 category"],
    [4, "singular string topic"],
    [5, "singular int64 position"],
    [20, "singular uint32 slowmode_seconds"],
    [30, "singular bytes sealed_name"],
    [31, "singular bytes sealed_topic"],
    [50, "singular bool forum"],
    [60, "singular bool library"],
  ],
  "CreateInvite": [
    [1, "singular bytes code_hash"],
    [2, "singular uint64 expires_at"],
    [3, "singular uint32 max_uses"],
    [4, "singular bytes invitee"],
    [10, "singular bytes code_key"],
  ],
  "CreateRole": [
    [1, "singular string name"],
    [2, "singular uint32 color"],
    [3, "singular uint64 permissions"],
    [4, "singular bool hoist"],
    [5, "singular bool mentionable"],
    [30, "singular bytes sealed_name"],
  ],
  "CreateWebhook": [
    [1, "singular uint64 channel"],
    [2, "singular string name"],
    [3, "singular bytes token_hash"],
    [4, "singular bytes relay_bot"],
  ],
  "CustomEmoji": [[1, "singular string name"], [2, "singular string type"], [3, "singular bytes image"]],
  "DeleteCategory": [[1, "singular uint64 category"]],
  "DeleteChannel": [[1, "singular uint64 channel"]],
  "DeleteMessage": [[1, "singular uint64 channel"], [2, "singular bytes message_id"]],
  "DeleteRole": [[1, "singular uint64 role"]],
  "DeleteWebhook": [[1, "singular uint64 webhook"]],
  "Edit": [
    [1, "singular uint64 target"],
    [2, "singular string body"],
    [3, "repeated CustomEmoji emoji"],
    [4, "repeated LinkPreview previews"],
    [5, "singular bytes target_ref"],
    [60, "singular bool deleted"],
    [70, "singular string title"],
    [71, "singular PostTags tags"],
    [72, "singular LibraryEdit library"],
  ],
  "EditBot": [[1, "singular bytes bot"], [2, "repeated ChannelGrant grants"], [3, "singular Signed card"]],
  "EditCategory": [
    [1, "singular uint64 category"],
    [2, "optional string name"],
    [3, "optional int64 position"],
    [30, "optional bytes sealed_name"],
  ],
  "EditChannel": [
    [1, "singular uint64 channel"],
    [2, "optional string name"],
    [3, "optional string topic"],
    [4, "optional uint64 category"],
    [5, "optional int64 position"],
    [6, "optional bool synced_with_category"],
    [20, "optional uint32 slowmode_seconds"],
    [30, "optional bytes sealed_name"],
    [31, "optional bytes sealed_topic"],
    [60, "singular ForumTags tags"],
    [70, "optional uint64 signed_until"],
  ],
  "EditRole": [
    [1, "singular uint64 role"],
    [2, "optional string name"],
    [3, "optional uint32 color"],
    [4, "optional uint64 permissions"],
    [5, "optional bool hoist"],
    [6, "optional bool mentionable"],
    [30, "optional bytes sealed_name"],
  ],
  "EntriesDelivery": [[1, "repeated Signed entries"]],
  "EntriesRequest": [[1, "singular uint64 after"], [2, "singular uint64 through"], [3, "singular bytes device"]],
  "EpochKey": [[1, "singular uint64 epoch"], [2, "singular bytes key"]],
  "ForumTag": [[1, "singular uint32 id"], [2, "singular string name"], [3, "singular bytes sealed_name"]],
  "ForumTags": [[1, "repeated ForumTag tags"]],
  "Found": [
    [1, "singular string name"],
    [2, "singular Signed owner_document"],
    [3, "singular SpaceKind kind"],
    [4, "optional uint64 everyone"],
    [30, "singular bytes names_key_id"],
    [31, "singular bytes sealed_name"],
  ],
  "HubMove": [
    [1, "singular uint64 space"],
    [2, "singular string to_domain"],
    [3, "singular MoveReason reason"],
    [4, "singular uint64 base_sequence"],
    [5, "repeated Signed reachability"],
  ],
  "Join": [
    [1, "singular bytes invite_code"],
    [2, "singular Signed identity_document"],
    [10, "singular bytes code_proof"],
    [11, "singular bytes code_hash"],
  ],
  "KeyringDelivery": [[1, "singular bytes device_key"], [2, "singular bytes request_seal_key"], [3, "singular bytes sealed_keyring"]],
  "KeyringRequest": [
    [1, "singular bytes seal_key"],
    [2, "optional uint64 before_epoch"],
    [91, "repeated bytes not_from"],
    [92, "singular bool for_names"],
    [93, "repeated uint64 epochs"],
  ],
  "KeysTold": [[1, "repeated EpochKey keys"], [2, "repeated SealedKeys sealed"]],
  "KeysWanted": [[1, "repeated MarkedText texts"]],
  "Keywords": [[1, "repeated string terms"], [2, "repeated string allow"]],
  "Kick": [[1, "singular bytes member"], [2, "singular string reason"], [30, "singular bytes sealed_reason"]],
  "Leave": [],
  "LibraryAddition": [[1, "singular uint64 version"], [2, "singular bytes version_ref"], [3, "singular LibraryFiles files"]],
  "LibraryEdit": [[1, "singular bool pre_release"], [2, "singular bool withdrawn"], [3, "singular string reason"]],
  "LibraryFile": [[1, "singular Attachment file"], [2, "singular bytes sha256"]],
  "LibraryFiles": [[1, "repeated LibraryFile files"], [2, "singular Attachment list"]],
  "LibraryItem": [[1, "singular LibraryKind kind"]],
  "LibraryVersion": [
    [1, "singular bool pre_release"],
    [2, "singular uint32 number"],
    [3, "singular bytes made_from"],
    [4, "singular LibraryFiles files"],
    [5, "singular bool withdrawn"],
    [6, "singular string reason"],
  ],
  "LinkPreview": [
    [1, "singular string url"],
    [2, "singular string title"],
    [3, "singular string description"],
    [4, "singular string site"],
    [5, "singular string image_type"],
    [6, "singular bytes image"],
  ],
  "Links": [[1, "repeated string allowed_domains"]],
  "LostBranch": [[1, "repeated Signed entries"]],
  "MarkedText": [[1, "singular uint64 epoch"], [2, "singular bytes nonce"], [3, "singular bytes key_mark"]],
  "Measurements": [[1, "singular uint64 at"], [2, "repeated RoundTrip round_trips"], [3, "singular uint32 activity_weight"]],
  "MoveRole": [[1, "singular uint64 role"], [2, "singular uint32 position"]],
  "NamesKeyStep": [[1, "singular bytes key_id"], [2, "repeated OlderKey older"]],
  "OlderKey": [[1, "singular bytes key_id"], [2, "singular bytes sealed"]],
  "PinList": [[1, "repeated PinnedMessage messages"]],
  "PinnedMessage": [[1, "singular uint64 id"], [2, "singular bytes hash"]],
  "Poll": [[1, "repeated string options"], [2, "singular bool several"], [3, "singular uint64 ends_at"]],
  "PollVote": [[1, "singular uint64 target"], [2, "singular bytes target_ref"], [3, "repeated uint32 choices"]],
  "PostState": [
    [1, "singular uint64 target"],
    [2, "singular bytes target_ref"],
    [3, "singular bool closed"],
    [4, "singular bool solved"],
  ],
  "PostTags": [[1, "repeated uint32 ids"]],
  "Reaction": [
    [1, "singular uint64 target"],
    [2, "singular string emoji"],
    [3, "singular CustomEmoji custom"],
    [4, "singular bool remove"],
    [5, "singular bytes target_ref"],
  ],
  "RemoveBot": [[1, "singular bytes bot"]],
  "ReplicaSet": [[1, "repeated string add"], [2, "repeated string remove"], [3, "singular ReplicaHomes homes"]],
  "RevokeInvite": [[1, "singular bytes code_hash"]],
  "RotateIdentity": [[1, "singular Signed statement"], [2, "singular Signed new_document"]],
  "RotateWebhook": [[1, "singular uint64 webhook"], [2, "singular bytes token_hash"]],
  "RoundTrip": [[1, "singular string domain"], [2, "singular uint32 ms"]],
  "SealedKeys": [[1, "singular bytes nonce"], [2, "repeated SealedStep steps"]],
  "SealedStep": [
    [1, "singular uint64 epoch"],
    [2, "singular bytes mark"],
    [3, "singular bytes key"],
    [4, "singular bytes by"],
    [5, "singular bytes to"],
  ],
  "SetCommunity": [
    [1, "optional string name"],
    [2, "optional bytes icon"],
    [3, "optional JoinPolicy join_policy"],
    [4, "optional uint32 retention_days"],
    [20, "optional VerificationLevel verification_level"],
    [21, "optional AutomodRules automod"],
    [22, "optional bytes offer_to"],
    [23, "optional Signed offer_order"],
    [24, "optional uint32 message_timer_seconds"],
    [30, "optional bytes names_key_id"],
    [31, "optional bytes sealed_name"],
  ],
  "SetMemberRoles": [[1, "singular bytes member"], [2, "repeated uint64 roles"]],
  "SetNickname": [[1, "singular bytes member"], [2, "singular string nickname"], [30, "singular bytes sealed_nickname"]],
  "SetOverwrite": [
    [1, "singular uint64 channel"],
    [2, "singular uint64 category"],
    [3, "singular uint64 role"],
    [4, "singular bytes member"],
    [5, "singular uint64 allow"],
    [6, "singular uint64 deny"],
  ],
  "Signed": [
    [1, "singular bytes body"],
    [2, "singular bytes signature"],
    [3, "singular bytes second"],
  ],
  "TakeOver": [[1, "singular bytes from"]],
  "Text": [
    [1, "singular string body"],
    [2, "singular bytes reply_to"],
    [3, "repeated Attachment attachments"],
    [4, "singular bytes profile_key"],
    [5, "repeated CustomEmoji emoji"],
    [6, "repeated LinkPreview previews"],
    [7, "singular bytes reply_ref"],
    [10, "singular string title"],
    [11, "singular uint64 thread"],
    [12, "singular bytes thread_hash"],
    [40, "singular WebhookMark webhook"],
    [41, "singular Command command"],
    [110, "singular CallNote call"],
    [111, "singular uint64 first_sent_at"],
    [120, "singular LibraryItem library_item"],
    [121, "singular LibraryVersion library_version"],
    [122, "singular LibraryAddition library_addition"],
    [130, "repeated uint32 tags"],
    [140, "singular Poll poll"],
  ],
  "Timeout": [
    [1, "singular bytes member"],
    [2, "singular uint64 until"],
    [3, "singular string reason"],
    [20, "singular bool approve"],
    [30, "singular bytes sealed_reason"],
  ],
  "Unban": [[1, "singular bytes member"]],
  "UpdateIdentity": [[1, "singular Signed document"]],
  "WebhookMark": [[1, "singular uint64 webhook"]],
};

/// Enum values of the enums those imported message fields reach.
const PINNED_ENUMS = {
  "CallNote": [["CALL_NOTE_NONE", 0], ["CALL_NOTE_MISSED", 1], ["CALL_NOTE_DECLINED", 2]],
  "ChannelKind": [["CHANNEL_KIND_TEXT", 0], ["CHANNEL_KIND_VOICE", 1]],
  "JoinPolicy": [["JOIN_POLICY_INVITE_ONLY", 0], ["JOIN_POLICY_OPEN", 1]],
  "LibraryKind": [["LIBRARY_KIND_UNSPECIFIED", 0], ["LIBRARY_KIND_RELEASES", 1], ["LIBRARY_KIND_DOCUMENT", 2]],
  "MoveReason": [["MOVE_REASON_MANUAL", 0], ["MOVE_REASON_PLACEMENT", 1], ["MOVE_REASON_FAILOVER", 2]],
  "ReplicaHomes": [["REPLICA_HOMES_UNSPECIFIED", 0], ["REPLICA_HOMES_ON", 1], ["REPLICA_HOMES_OFF", 2]],
  "SpaceKind": [["SPACE_KIND_COMMUNITY", 0], ["SPACE_KIND_DIRECT", 1], ["SPACE_KIND_GROUP", 2]],
  "VerificationLevel": [["VERIFICATION_LEVEL_NONE", 0], ["VERIFICATION_LEVEL_WAIT", 1], ["VERIFICATION_LEVEL_APPROVAL", 2]],
};

const PRIMITIVES = new Set([
  "double", "float", "int32", "int64", "uint32", "uint64", "sint32", "sint64",
  "fixed32", "fixed64", "sfixed32", "sfixed64", "bool", "string", "bytes",
]);

function stripComments(text) {
  return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
}

function matchingBrace(text, open) {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    if (text[i] === "{") depth++;
    else if (text[i] === "}" && --depth === 0) return i;
  }
  return -1;
}

function normalizeType(type) {
  if (type.startsWith("map")) {
    return { label: "map", type: type.replace(/\s+/g, "").replace(",", ", ") };
  }
  return { label: null, type: type.replace(/^\./, "").split(".").at(-1) };
}

function parseMessages(proto, label) {
  const clean = stripComments(proto);
  const messages = new Map();
  const marker = /\bmessage\s+([A-Za-z_]\w*)\s*\{/g;
  for (const start of clean.matchAll(marker)) {
    const open = clean.indexOf("{", start.index);
    const close = matchingBrace(clean, open);
    if (close < 0) throw new Error(`${label}: unterminated message ${start[1]}`);
    const body = clean.slice(open + 1, close);
    const fields = [];
    const field = /(?:(optional|repeated)\s+)?(map\s*<[^>]+>|[A-Za-z_][\w.]*)\s+([A-Za-z_]\w*)\s*=\s*(\d+)\s*(?:\[[^\]]*\])?\s*;/g;
    for (const match of body.matchAll(field)) {
      const normalized = normalizeType(match[2]);
      const labelOf = normalized.label ?? (match[1] ?? "singular");
      fields.push({
        number: Number(match[4]),
        name: match[3],
        type: normalized.type,
        signature: `${labelOf} ${normalized.type} ${match[3]}`,
      });
    }
    const numbers = new Set();
    const names = new Set();
    for (const f of fields) {
      if (numbers.has(f.number)) throw new Error(`${label}: duplicate ${start[1]} field number ${f.number}`);
      if (names.has(f.name)) throw new Error(`${label}: duplicate ${start[1]} field name "${f.name}"`);
      numbers.add(f.number);
      names.add(f.name);
    }
    fields.sort((a, b) => a.number - b.number);
    messages.set(start[1], fields);
  }
  return messages;
}

function parseEnums(proto, label) {
  const clean = stripComments(proto);
  const enums = new Map();
  const marker = /\benum\s+([A-Za-z_]\w*)\s*\{([^}]*)\}/g;
  for (const match of clean.matchAll(marker)) {
    const values = [];
    const value = /([A-Za-z_]\w*)\s*=\s*(-?(?:0x[0-9a-fA-F]+|\d+))\s*(?:\[[^\]]*\])?\s*;/g;
    for (const v of match[2].matchAll(value)) values.push([v[1], Number(v[2])]);
    if (!values.length) throw new Error(`${label}: enum ${match[1]} has no readable values`);
    const names = new Set();
    const numbers = new Set();
    for (const [name, number] of values) {
      if (names.has(name)) throw new Error(`${label}: duplicate enum value ${match[1]}.${name}`);
      if (numbers.has(number) && match[1] !== "ErrorCode") {
        // Proto3 allows aliases only with allow_alias; none here does.
        throw new Error(`${label}: duplicate enum number ${match[1]}.${name}`);
      }
      names.add(name);
      numbers.add(number);
    }
    values.sort((a, b) => a[1] - b[1] || a[0].localeCompare(b[0]));
    enums.set(match[1], values);
  }
  return enums;
}

function fieldTypes(type) {
  if (type.startsWith("map<")) {
    const inner = type.slice(4, -1);
    const comma = inner.indexOf(",");
    return [inner.slice(0, comma).trim(), inner.slice(comma + 1).trim()];
  }
  return [type];
}

/// The pins a set of proto texts implies: local messages, imported message
/// types reachable from them, and the enums those fields use.
export function savedStatePins(clientProto, otherProtos = []) {
  const local = parseMessages(clientProto, "client.proto");
  const otherMessages = new Map();
  const otherEnums = new Map();
  for (const [index, proto] of otherProtos.entries()) {
    for (const [name, fields] of parseMessages(proto, `import ${index}`)) otherMessages.set(name, fields);
    for (const [name, values] of parseEnums(proto, `import ${index}`)) otherEnums.set(name, values);
  }
  const imported = new Set();
  const enums = new Set();
  const seen = new Set();
  const visitType = (raw) => {
    const name = raw.replace(/^\./, "").split(".").at(-1);
    if (PRIMITIVES.has(name) || seen.has(name)) return;
    if (local.has(name)) { seen.add(name); for (const f of local.get(name)) for (const t of fieldTypes(f.type)) visitType(t); return; }
    if (otherMessages.has(name)) {
      seen.add(name);
      imported.add(name);
      for (const f of otherMessages.get(name)) for (const t of fieldTypes(f.type)) visitType(t);
      return;
    }
    if (otherEnums.has(name)) { enums.add(name); return; }
  };
  for (const fields of local.values()) for (const f of fields) for (const t of fieldTypes(f.type)) visitType(t);
  return {
    messages: local,
    imported: new Map([...imported].sort().map((name) => [name, otherMessages.get(name)])),
    enums: new Map([...enums].sort().map((name) => [name, otherEnums.get(name)])),
  };
}

function pinnedFields(entries) {
  return new Map(Object.entries(entries).map(([name, fields]) =>
    [name, fields.map(([number, signature]) => ({ number, signature }))]));
}

function changesForMessages(label, actual, expected, changes) {
  for (const [name, fields] of actual) {
    const pinned = expected.get(name);
    if (!pinned) {
      changes.push(`  ${label}: added message ${name}: ${fields.length} field(s)`);
      continue;
    }
    const byNumber = new Map(pinned.map((f) => [f.number, f]));
    const actualNumbers = new Set();
    for (const f of fields) {
      actualNumbers.add(f.number);
      const p = byNumber.get(f.number);
      if (!p) changes.push(`  ${label} ${name}: added field ${f.number}: ${f.signature}`);
      else if (p.signature !== f.signature) changes.push(`  ${label} ${name}: changed field ${f.number}: ${p.signature} -> ${f.signature}`);
    }
    for (const p of pinned) if (!actualNumbers.has(p.number)) changes.push(`  ${label} ${name}: removed field ${p.number}: ${p.signature}`);
  }
  for (const name of expected.keys()) if (!actual.has(name)) changes.push(`  ${label}: removed message ${name}`);
}

function changesForEnums(actual, expected, changes) {
  for (const [name, values] of actual) {
    const pinned = expected.get(name);
    if (!pinned) { changes.push(`  enum: added enum ${name}`); continue; }
    const pinnedByName = new Map(pinned.map(([v, n]) => [v, n]));
    const actualNames = new Set();
    for (const [v, n] of values) {
      actualNames.add(v);
      if (!pinnedByName.has(v)) changes.push(`  enum ${name}: added value ${v} = ${n}`);
      else if (pinnedByName.get(v) !== n) changes.push(`  enum ${name}: changed ${v} = ${pinnedByName.get(v)} -> ${n}`);
    }
    for (const [v] of pinned) if (!actualNames.has(v)) changes.push(`  enum ${name}: removed value ${v}`);
  }
  for (const name of expected.keys()) if (!actual.has(name)) changes.push(`  enum: removed enum ${name}`);
}

/// Checks the pinned saved-state messages, imported types and enum values.
export function checkClientState({
  clientProto,
  otherProtos = [],
  pinned = PINNED,
  pinnedImported = PINNED_IMPORTED,
  pinnedEnums = PINNED_ENUMS,
}) {
  const actual = savedStatePins(clientProto, otherProtos);
  const changes = [];
  changesForMessages("saved", actual.messages, pinnedFields(pinned), changes);
  changesForMessages("imported", actual.imported, pinnedFields(pinnedImported), changes);
  const enumExpected = new Map(Object.entries(pinnedEnums));
  changesForEnums(actual.enums, enumExpected, changes);
  return { changes, actual };
}

const isMain = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const others = readdirSync(PROTO_DIR)
    .filter((f) => f.endsWith(".proto") && f !== "client.proto")
    .sort()
    .map((f) => readFileSync(resolve(PROTO_DIR, f), "utf8"));
  const actual = savedStatePins(readFileSync(CLIENT_PROTO, "utf8"), others);
  if (process.argv.includes("--print-pins")) {
    const out = {
      imported: Object.fromEntries([...actual.imported].map(([name, fields]) => [name, fields.map((f) => [f.number, f.signature])])),
      enums: Object.fromEntries(actual.enums),
    };
    console.log(JSON.stringify(out, null, 2));
    process.exit(0);
  }
  const { changes } = checkClientState({ clientProto: readFileSync(CLIENT_PROTO, "utf8"), otherProtos: others });
  if (changes.length) {
    console.error(`Saved client state changed from its pinned snapshot:\n${changes.join("\n")}`);
    console.error("Keep new state in the module that owns it (and its own saved message), not in this large shared object.");
    console.error("If this compatible saved-state addition is truly required, update PINNED in scripts/client-state.mjs deliberately.");
    process.exit(1);
  }
  const fields = [...actual.messages.values()].reduce((n, f) => n + f.length, 0);
  console.log(`ClientState and its ${actual.messages.size - 1} nested saved messages match the pinned snapshot (${fields} fields, ${actual.messages.get("ClientState").length} in ClientState; ${actual.imported.size} imported types and ${actual.enums.size} enums pinned).`);
}
