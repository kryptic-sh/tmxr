# Resurrect restores a session group as linked windows

2026-10-20

`resurrect` saves a group's members with their windows linked, not as a group,
so a restored server has no group and members no longer follow each other
(`resurrect.rs`, `groups.rs`). Saving the group needs a field in the save file.
