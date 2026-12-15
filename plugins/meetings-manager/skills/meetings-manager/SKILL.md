---
name: meetings-manager
description: Schedule, book, edit or look up Outlook meetings through the meetings-manager MCP tools. Use whenever the user wants to schedule or book a meeting, find a free time with one or more people, check someone's availability, resolve a colleague by name to an email, list their meetings, or edit/reschedule an existing meeting. Triggers on "schedule a meeting with X", "find a time with X", "is X free", "book 30 minutes with", "invite X to", "move my meeting".
---

# Meetings via meetings-manager MCP

The `meetings-manager` MCP server talks to Outlook as the signed-in user. Use its tools, not raw Graph calls.

## Tools

- `resolve_person`: turn a name into an email and identity.
- `availability`: check whether people are free in a window.
- `free_slots`: find mutually free slots for a set of attendees.
- `schedule_meeting`: create the meeting; `room: true` books a free room in the user's saved building, `room_id` a specific one. **Sends real invites to attendees.**
- `list_meetings`: list existing meetings, with the ids `update_meeting` takes.
- `find_rooms`: rooms in the saved building that fit, best first, free or busy for a slot.
- `update_meeting`: move a meeting the user organizes, change its people, subject, description or room, or add Teams. `series: true` changes the whole series (time of day only). **Emails the update to every attendee.**

## Workflow

1. Resolve every attendee with `resolve_person`. If a name is ambiguous or has several matches, ask the user which one. Never guess.
2. Call `free_slots` with the attendees, duration (default 30 min) and the date range the user gave.
3. Propose the best slot(s) and get explicit user confirmation of time, attendees, subject and duration.
4. Call `schedule_meeting` with `dry_run` first and show the user the result. Only after they confirm, call it again for real.
5. Report the outcome (time, attendees, subject).

Never call `schedule_meeting` or `update_meeting` for real without confirmation in this conversation: both email other people.

## Changing a meeting

1. `list_meetings` for the days around it; pick the one the user means (`mine: true` only; ask if several match).
2. If it moves, check the attendees with `free_slots` or `availability`. A booked room moves with it and must be free at the new time; the tool says so if it is not (then offer `room: true` for another room, or `no_room`).
3. `update_meeting` with `dry_run: true`, show the user the `changes` list, then call it again for real after they confirm.

Cancelling a meeting is not supported.

## Errors

If a tool says the user is not logged in, tell them to run `meetings-manager login` in a terminal, then retry. Do not try to authenticate yourself.

## Fallback

The same operations exist as CLI commands (`meetings-manager --help`) if the MCP tools are unavailable.
