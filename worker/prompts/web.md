<!-- A web tool of scratchcrew serve can fail for a reason that does not depend on its arguments.
These are its answers then, and the section of the first message of a worker that names such tools.
Each part starts with a comment line that names it, and takes the values in braces. User:
app/crates/web/src/reach.rs. -->
<!-- part web-closed -->
{TOOL} did not try this address: {EVIDENCE}. So a filter or the network closes the web here, at least for sites that no call reached before. Such an address fails the same way, and so does a command that downloads from it. Do not try new addresses. {REACHED} {INSTEAD}
<!-- part command-closed -->
This command failed on the way to the web, and the way is closed here: {EVIDENCE}. A download from a site that no call reached before fails the same way, in each command and tool. Do not try other addresses or mirrors. {REACHED} {INSTEAD}
<!-- part search-closed -->
web_search did not ask the search server: {EVIDENCE}. So another search fails the same way. {INSTEAD}
<!-- part start -->
## The web

These parts of the web do not work on this computer now:

{LINES}

Do not try them. {INSTEAD}
<!-- part start-web -->
- the web: {EVIDENCE}. Each site that no call reached before fails the same way, in web_fetch, in code_index of an address of the web and in commands that download from the web. {REACHED}
<!-- part start-search -->
- web_search: {EVIDENCE}.
<!-- part reached -->
These sites answered before, and their calls still go out: {SITES}.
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
