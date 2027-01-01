# Automatic daily and weekly reports

Status: approved in conversation, 2027-01-02.

## Intent
The user forgot to generate the report for 2027-01-01 before midnight.
Finished days and weeks must get their report without a manual click.

## Behaviour
- ChronoLog checks for missing reports at startup and right after the date changes,
  also while hidden in the tray or paused. A PC that was off or asleep catches up
  the next time the check runs.
- Daily: every past day with recorded activity gets a report, including older days
  from before this feature. Today is never reported automatically.
- Weekly: every finished ISO week (Monday to Sunday) with recorded activity gets a
  report. It is due from Monday 00:00, so that all of Sunday is included.
- A report counts if no activity was recorded after it was made. One that misses later
  activity is partial: a final one is still created. Existing reports are never changed
  or deleted.
- A complete report made by hand counts, so no second one is created. Instants are
  compared, so a change of time zone does not duplicate reports.
- Output is the usual `.md` and `.json` pair in the reports folder. No popups.
- A failure is shown in the window and retried later.

## Non-goals
No Windows Task Scheduler, no new settings, no notifications.

## Approaches
1. Check for finished periods without a report (chosen): survives shutdown and sleep.
2. Timer at 00:00: misses the report if the PC is off or asleep.
3. Windows Task Scheduler: needs extra setup and a second way to start the program.

## Left to the builder
Where the check lives, how often it compares the date, and retry timing.
