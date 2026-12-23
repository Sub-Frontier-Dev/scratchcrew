<!-- A web tool of scratchcrew serve can fail for a reason that does not depend on its arguments.
These are its answers then, and the section of the first message of a worker that names such tools.
Each part starts with a comment line that names it, and takes the values in braces. User:
app/src/reach.rs. -->
<!-- part web-closed -->
{TOOL} did not try the web: {EVIDENCE}. So the way to the web is closed, and another address fails the same way. {INSTEAD}
<!-- part search-closed -->
web_search did not ask the search server: {EVIDENCE}. So another search fails the same way. {INSTEAD}
<!-- part start -->
## The web

These tools do not work on this computer now:

{LINES}

Do not call them. {INSTEAD}
<!-- part start-web -->
- web_fetch, and code_index of an address of the web: {EVIDENCE}.
<!-- part start-search -->
- web_search: {EVIDENCE}.
<!-- part instead -->
Use the sources on this computer: the files of the repository, the libraries that the code index lists, and code_index with a folder on this computer.
<!-- part evidence-web -->
the last {CALLS} calls of web_fetch, to {KEYS} different sites, failed the same way, {CAUSE}
<!-- part evidence-search -->
the last {CALLS} searches failed the same way, {CAUSE}
<!-- part evidence-search-start -->
the search server did not answer at the start of this worker
<!-- part cause-answer -->
with the answer {STATUS} and the same page each time
<!-- part cause-no-name -->
because the host name does not resolve
<!-- part cause-refused -->
because the connection is refused
<!-- part cause-timeout -->
because no answer came in time
<!-- part cause-no-connection -->
because the connection failed
<!-- part cause-engines -->
because the search engines behind the search server failed
