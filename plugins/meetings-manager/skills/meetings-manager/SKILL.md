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
- `schedule_meeting`: create the meeting. **Sends real invites to attendees.**
- `list_meetings`: list existing meetings (if the server exposes it).

## Workflow

1. Resolve every attendee with `resolve_person`. If a name is ambiguous or has several matches, ask the user which one. Never guess.
2. Call `free_slots` with the attendees, duration (default 30 min) and the date range the user gave.
3. Propose the best slot(s) and get explicit user confirmation of time, attendees, subject and duration.
4. Call `schedule_meeting` with `dry_run` first and show the user the result. Only after they confirm, call it again for real.
5. Report the outcome (time, attendees, subject).

Never call `schedule_meeting` for real without confirmation in this conversation: it emails other people.

## Errors

If a tool says the user is not logged in, tell them to run `meetings-manager login` in a terminal, then retry. Do not try to authenticate yourself.

## Fallback

The same operations exist as CLI commands (`meetings-manager --help`) if the MCP tools are unavailable.
