# Messages owned by arc-app: its error codes, document banners and the descriptions of its
# built-in settings.
# Identifiers are registered in crates/arc-app/src/error.rs, application.rs and settings.rs.

app-settings-invalid-key = The setting key { $key } is not valid.
app-settings-duplicate-key = The setting { $key } is already registered.
app-settings-default-mismatch = The default value of the setting { $key } does not match its type.
app-settings-unknown-key = The setting { $key } does not exist.
app-settings-type-mismatch = The value of the setting { $key } is not valid for its type.
app-settings-scope-not-allowed = The setting { $key } cannot be set at the { $scope } level.
app-settings-path-conflict = The setting { $key } cannot be stored because another value occupies its place in the file.
app-settings-file-read-failed = The settings file { $path } could not be read.
app-settings-file-write-failed = The settings file { $path } could not be saved.
app-settings-file-malformed = The settings file { $path } is damaged. It was renamed and the defaults are used.
app-settings-file-too-large = The settings file { $path } is too large. It was renamed and the defaults are used.
app-settings-file-set-aside-failed = The damaged settings file { $path } could not be renamed.
app-settings-locked = The setting { $key } is locked by the system settings and cannot be changed here.
app-managed-read-failed = The system settings file { $path } could not be read, so the application did not start.
app-managed-invalid = The system settings file { $path } is not valid settings TOML, so the application did not start.
app-managed-untrusted = The system settings file { $path } or its folder is not owned by the administrator or is writable by other users, so the application did not start.
app-locale-invalid-tag = The text { $tag } is not a language tag.
app-locale-catalog-invalid = The message catalog for { $tag } contains errors.
app-locale-catalog-too-large = The message catalog for { $tag } is too large.
app-locale-fallback-missing = The catalog for the fallback language { $tag } is missing.
app-log-invalid-config = The logging setting { $field } is not valid.
app-log-io = The log file could not be written.
app-file-none-chosen = No file was chosen. If no file dialog opens on this system, type { $command } path=<file> in the command line.
app-macro-write-failed = The macro could not be written to the file.
app-recent-not-found = The file { $path } is not in the recent files.
app-thumbnail-too-large = The preview image is larger than the allowed size.
app-thumbnail-invalid = The preview image is not a PNG image.
app-thumbnail-io = The preview image could not be saved or removed.
app-instance-directory = The folder for the running application's channel is not private to your user account, so the files were not sent to it.
app-instance-io = The channel to the running application could not be used.
app-instance-busy = The running application did not answer in time.
app-instance-invalid-path = A file name cannot be sent to the running application because it is not valid text.
app-instance-message-too-large = Too many files were given to send to the running application.
app-instance-path-too-long = The folder for the running application's channel is too long for a local socket: the socket path is { $length } bytes and the limit is { $limit } bytes.
app-setting-assistant-address = Address of the model the assistant panel talks to.
app-setting-assistant-model = Name of the model the assistant panel talks to.
app-setting-automation-enabled = Allows other programs to control the application through the local automation socket.
app-setting-automation-grants = The automation clients and their grants, kept in the user settings and not edited here.
app-automation-failed = The automation socket could not be started.
app-automation-client-invalid = The client name is empty, too long or contains control characters.
app-assistant-address-refused = The address must start with http:// and be on this computer, for example http://localhost:8080/v1.
app-assistant-model-missing = Enter the name of the model.
app-assistant-unreachable = The model does not answer. Check that it runs at the address.
app-assistant-refused = The model refused the request ({ $status }). { $reason }
app-assistant-answer-invalid = The model gave an answer the application cannot read.
app-assistant-too-many-steps = The assistant stopped: the request needed too many steps.
app-recent-too-many-pinned = No more files can be pinned.
app-product-invalid-id = The identifier { $id } is not valid.
app-product-duplicate = { $id } is already registered.
app-product-unknown-type = The extractor { $id } names the object type { $type }, which is not registered.
app-file-unsupported-type = The file { $path } is not of a type this application can use.
app-document-unknown = The document is not open.
app-document-read-only = The file { $path } is open read-only and cannot be saved.
app-document-held = The file { $path } is open in another tab and cannot be a save target here.
app-document-unprotected = This document is not protected by recovery. Its unsaved changes are lost if the application stops; save it to keep them.
app-document-no-path = The document has not been saved yet. Choose a file to save it to.

app-banner-locked = { $user } on { $host } is editing this file with { $application }. It is open read-only.
app-banner-locked-unknown = Another application is editing this file. It is open read-only.
app-banner-locked-anonymous = Another user on { $host } is editing this file with { $application }. It is open read-only.
app-banner-stale-lock = This file was left locked by { $user } on { $host } with { $application }, which is no longer running. It is open read-only until you take over the lock.
app-banner-stale-lock-anonymous = This file was left locked on { $host } by { $application }, which is no longer running. It is open read-only until you take over the lock.
app-banner-newer-format = This file was saved in format { $version }, which is newer than this application supports. It is open read-only.
app-banner-recovered-copy = The file changed after these changes were made. They were recovered onto the earlier version as a new document.
app-banner-take-over = Take over the lock

app-setting-ui-language = The language of the user interface, or "system" to follow the operating system.
app-setting-log-level = The most detailed level written to the log files.
app-setting-log-max-file-bytes = The size at which a log file is replaced by a new one, in bytes.
app-setting-log-max-files = The number of log files kept.
app-setting-recent-max-entries = The number of unpinned files kept in the recent files list.
app-setting-ui-theme = The color theme: light, dark, high_contrast_light or high_contrast_dark.
app-setting-ui-density = The spacing of the user interface: compact, standard or comfortable.
app-setting-ui-scale = The size of the user interface in percent, from 75 to 300.
app-setting-ui-scroll-device = What you scroll the drawing with: auto, mouse or touchpad. A mouse wheel zooms and a touchpad pans; choose one if auto takes your device for the other.

app-settings-search = Search settings
app-settings-reset = Reset
app-settings-section-interface = Interface
app-settings-section-files = Files and log
app-settings-section-product = Product

app-log-empty = No log records yet.

app-recovery-title = Unsaved changes from an earlier session
app-recovery-entry = { $name }: { $records } unsaved changes
app-recovery-untitled = Untitled document
app-recovery-unreadable = These changes cannot be read.
app-recovery-recover = Recover
app-recovery-compare = Compare
app-recovery-discard = Discard
app-recovery-later = Decide later
app-recovery-compare-base = Saved file: { $path }
app-recovery-compare-no-base = The document was never saved.
app-recovery-compare-unchanged = The saved file is unchanged since these changes were made.
app-recovery-compare-changed = The saved file changed or is missing; the changes would be recovered as a new document.
app-recovery-compare-objects = The saved file holds { $objects } objects.
app-recovery-compare-records = { $records } changes would be replayed.

app-command-file-new = New
app-command-file-new-description = Opens a new, empty document.
app-command-file-open = Open…
app-command-file-open-description = Opens a document from a file.
app-command-file-save = Save
app-command-file-save-description = Saves the active document to its file.
app-command-file-save-as = Save As…
app-command-file-save-as-description = Saves the active document to another file.
app-command-file-close = Close
app-command-file-close-description = Closes the active document.
app-command-quit = Quit
app-command-quit-description = Ends the application after asking about unsaved changes.
app-command-full-screen = Full Screen
app-command-full-screen-description = Shows the window on the whole screen, or gives it its frame back.
app-command-undo = Undo
app-command-undo-description = Undoes the last change of the active document.
app-command-redo = Redo
app-command-redo-description = Redoes the last undone change of the active document.
app-command-select = Select
app-command-select-description = Changes the selection.
app-command-select-clear = Clear Selection
app-command-select-clear-description = Clears the selection.
app-command-macro-record-start = Start Recording Macro
app-command-macro-record-start-description = Starts recording the commands you run as a macro.
app-command-macro-record-stop = Stop Recording Macro
app-command-macro-record-stop-description = Stops recording and saves the macro to a file.

app-dialog-all-types = All supported files
app-dialog-unsaved = This document has unsaved changes. Save them before closing?
app-history-command = Command: { $text }
app-history-ran = Done: { $command }
app-history-cancel = *Cancel*
app-close-save = Save
app-close-discard = Don't Save
app-close-cancel = Cancel
app-window-failed = The application window could not be opened.
app-window-surface-failed = The graphics device cannot draw into the application window.
app-window-size-refused = The graphics device cannot draw a window this large. The picture keeps the last size that worked; make the window smaller.
app-start-ended-early = The last start ended before the window showed. This one draws another way if the computer offers one. The log of the last start is { $path }.

app-menu-file = File
app-menu-edit = Edit
app-menu-view = View
app-menu-view-zoom-extents = Zoom to Extents
app-menu-view-reset-layout = Reset Layout
app-workspaces = Workspaces
app-workspace-default = Default
app-workspace-save = Update
app-workspace-save-as = Save As…
app-workspace-rename = Rename…
app-workspace-delete = Delete
app-workspace-reset = Reset
app-workspace-export = Copy as Text
app-workspace-import = Add from Text…
app-workspace-name = Workspace name
app-workspace-text = Workspace text
app-workspace-ask-delete = Delete this workspace?
app-workspace-unreadable = The workspaces file cannot be read, so layout changes are not kept after this session.
app-workspace-name-refused = Another workspace has this name. Type a different one.
app-workspace-ok = OK
app-status-cursor = X { $x }   Y { $y }
app-status-no-cursor = X -   Y -
app-file-new-done = Created a new document.
app-file-opened = Opened { $name }
app-file-saved = Saved { $name }
app-file-closed = Closed { $name }
app-file-closed-new = Closed the document.
app-file-kept-open = The document was not closed because it has unsaved changes.
app-tab-close = Close this document
app-status-working = Preparing the drawing…
app-status-keys = Enter: accept, Esc: cancel
app-ribbon-fold = Hide the tools (Ctrl+F1)
app-ribbon-unfold = Show the tools (Ctrl+F1)

app-start-recent = Recent documents
app-start-recent-none = No recent documents
app-start-recent-none-hint = Documents you open or save are listed here. You can also drop a file on the window.
app-start-pin = Pin to the top
app-start-unpin = Unpin
app-start-forget = Take off the list
app-start-missing = File not found
app-start-modified-now = Just now
app-start-modified-minutes = { $count ->
    [one] { $count } minute ago
   *[other] { $count } minutes ago
}
app-start-modified-hours = { $count ->
    [one] { $count } hour ago
   *[other] { $count } hours ago
}
app-start-modified-days = { $count ->
    [one] Yesterday
   *[other] { $count } days ago
}
app-secrets-invalid = The address or the key is empty.
app-secrets-store = The system's credential store could not be used.

app-assistant-chat = Conversation
app-assistant-external = Other programs
app-assistant-address = Address
app-assistant-model = Model
app-assistant-save = Save
app-assistant-settings = Model settings
app-assistant-start = Talk about the open document
app-assistant-start-hint = The assistant answers through a model that runs on this computer. You are asked before each change it makes.
app-assistant-scope = Your message and what the assistant reads from the open document go to { $address }.
app-assistant-message = Message
app-assistant-send = Send
app-assistant-stop = Stop
app-assistant-clear = New conversation
app-assistant-working = Working…
app-assistant-you = You
app-assistant-name = Assistant
app-assistant-used = Used { $name }
app-assistant-not-used = { $name } was not carried out
app-assistant-unavailable = This window cannot be connected to an assistant.
app-assistant-none = No assistant is allowed
app-assistant-none-hint = An allowed assistant on this computer can read the open document. You are asked before each change it makes.
app-assistant-allow = Allow an Assistant
app-assistant-connected = Connected to the open document.
app-assistant-waiting = Allowed, not connected yet.
app-assistant-copy = Copy Connection Settings
app-assistant-copy-hint = Paste the settings into the assistant's list of Model Context Protocol servers.
app-assistant-no-cli = The command-line program that connects an assistant is not in the folder of the application.
app-assistant-revoke = Remove Access
app-assistant-failed = Programs cannot connect ({ $code }).
app-assistant-ask = Apply “{ $command }” to { $document }?
app-assistant-ask-undo = Undo the last change in { $document }?
app-assistant-ask-redo = Redo the last undone change in { $document }?
app-assistant-effect = Objects: { $created } new, { $modified } changed, { $deleted } deleted.
app-assistant-apply = Apply
app-assistant-decline = Decline
app-assistant-apply-run = Apply This and the Next { $count }
app-assistant-unasked = The assistant can make { $count } more changes without asking.
app-assistant-ask-again = Ask Again
app-permission-read = Read documents
app-permission-edit = Change documents
app-permission-file-read = Read files
app-permission-file-write = Write files
app-permission-network = Use the network
app-permission-process = Start programs
app-permission-settings = Change settings
