# Play recovery and F10 controls

**Recovery** requires three valid player samples spaced at least one second apart and three distinct high-draw reports. If confirmation is absent, the saved recipe stays unchanged. A retry never trains recovery.

**Graphics profiles** now include Quality, Balanced, Performance and Latency. They set lighting, directional shadows, reflections, indirect lighting and volumetrics. Latency also turns off frame generation and motion blur. Environment overrides stay in force. Normal restart rules apply. Save a named preset first to keep personal choices.

## Switch a local profile

Launch with the standard profile list. Save first and wait for writes to finish. In F10 → Controls → Save profile, choose a populated profile.

- **Switch now** saves a recovery snapshot of the destination under LocalAppData in `jaxe/live-backups`. Wait for the new label, reopen the load menu and **load a story slot**. The loaded world does not change until you reload. New saves go to that profile. Writes and deletes are blocked until the title receives story data. A background read can also satisfy this check.
- **Play a copy** creates a separate profile. You can experiment without changing the source. A plain name uses the original restart flow.
- Save containers, the storage drive, local user ID, displayed name and slot labels follow the selection. Existing updates are rejected after a switch. Already open Windows file handles keep their original files. The save account number stays compatible with existing saves. There is no network sign-in.
- The launcher lists working copies on its next start. Its active choice stays unchanged. Select the desired profile there to continue from it.

## Transfer saves during play

**Portable save** exports the newest complete XGameSave versions and local storage to a timestamped `.jaxesave` under LocalAppData in `jaxe/portable`. Restore selects the largest numeric timestamp. The format checks the service, account, title, size and digest before publishing a new profile. Older live snapshots can contain save containers alone. To recover a live backup, copy its file into the portable folder with a newer numeric name, then restore. ZIP actions still restart.

Keep snapshots private and use only trusted personal files. Wait for storage activity to finish before exporting. A check mark indicates export completion, an ellipsis means busy and a warning indicates failure. Start with disposable profiles and keep a separate backup.
