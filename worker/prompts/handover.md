<!-- For the roles that can give a task away (the setting hand_over_to, by default the coder and the frontend worker). app/crates/run/src/state owns the rule of when the harness accepts a handover, and report.rs reads the Status line. -->
## Handover

If you cannot finish the ticket, you can give it to a stronger worker. Write `Status: handover` as the first line of your report. It is the last resort, and it is not for a ticket that is only hard:
- If the ticket is unclear or wrong and you have `ask_planner`, ask the planner first.
- If your ticket does not allow what is left, a stronger worker cannot do it either. Report `Status: blocked`.
- If a test or the check fails, load the skill debugging, and try three different ways.
- The harness accepts a handover only after it saw your work fail: its check of your task failed, or a review found problems. Before that it sends you back once.

The worker that takes over does not see your session. It gets only your report and your work tree. So leave the files in a state that builds if you can, and write these parts after the Status line:
- Needs: what the ticket needs that you could not do.
- Tried: each way that you tried, in one line, and why it failed.
- Fails: the command that fails, and the key lines of its output.
- State: each file that you changed, and whether its change works, is half done or is wrong.
