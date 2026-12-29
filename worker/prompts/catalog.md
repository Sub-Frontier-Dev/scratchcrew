<!-- The sentences of the catalog of the code index: what `scratchcrew index` prints and what the tool
code_index answers. Each part starts with a comment line that names it, and takes the values in braces.
User: app/crates/index/src/index/catalog.rs. -->
<!-- part catalog-new-library-projects-since-the -->
New library projects since the last index: {FRESH}. Look up their API there before you use them.
<!-- part catalog-not-indexed -->
Not indexed: {ENTRY} {VERSION} ({YET})
<!-- part catalog-not-indexed-more-libraries -->
Not indexed: {MISSING} more libraries
<!-- part catalog-other-build -->
The build files or the patches changed since the last build, so these libraries can have another version or other code than the project needs: {LIBRARIES}. Only a build tells what the project uses. If you can run commands, run scratchcrew index --build in the repository, and then do what its answer says.
<!-- part catalog-other-installed -->
The build files of this repository ask for another version of these libraries than the installed or locked one, and the index has the installed or locked one: {LIBRARIES}. If you can run commands, bring the lock file and the installed libraries up to date with the package manager of the project, and then run scratchcrew index in the repository.
<!-- part catalog-version-only -->
{ENTRY} {VERSION}
<!-- part catalog-version-and-named -->
{ENTRY} {VERSION} (the project names {NAMED})
<!-- part catalog-and-more -->
, and {MORE} more
<!-- part catalog-look-up-every-name-from -->
Look up every name from a library in these projects before you use it. Do not write it from memory.
<!-- part catalog-projects-of-related-libraries-other -->
Projects of related libraries (other modules of your libraries, and the libraries that they use): {SHOWN}{MORE}
<!-- part catalog-more-related-libraries-are-being -->
More related libraries are being indexed in the background.
<!-- part catalog-on-their-way -->
On their way into the index: {SHOWN}{MORE}. A lookup of a name in one of them waits for that library.
<!-- part catalog-on-their-way-unnamed -->
A job in the background still looks for more libraries of this project. A lookup waits for the library that it needs.
<!-- part catalog-not-searched-yet -->
This answer does not cover {COUNT} libraries that are still on their way into the index: {SHOWN}{MORE}. Look the name up again in a minute to search them too.
<!-- part catalog-not-searched-unnamed -->
A job in the background still looks for more libraries of this project, and this answer does not cover them. Look the name up again in a minute.
<!-- part catalog-not-searched-closed -->
{COUNT} libraries of the build are not in the index, so this answer does not cover them: {SHOWN}{MORE}. The way to the web is closed now, so nothing can download their sources.
<!-- part catalog-if-you-do-not-know -->
If you do not know the project of a name, call code_lookup with the name. It searches all of these projects at once.
<!-- part catalog-libraries-that-other-libraries-use -->
{OTHER} libraries that other libraries use are not indexed yet.
<!-- part catalog-not-searched -->
{COUNT} libraries of the build are not in the index yet, so this answer does not cover them: {SHOWN}{MORE}. If you have the tool code_index, it adds a library by its name.
<!-- part catalog-over-the-limit -->
The setting SCRATCHCREW_INDEX_RELATED keeps {COUNT} of these libraries out of the index, because it limits the number of related libraries.
<!-- part catalog-the-platforms-of-this-build -->
The platforms of this build manage {MANAGED} libraries. To find the name of a library that the build needs, run: scratchcrew artifacts WORD
<!-- part catalog-if-you-have-the-code -->
If you have the code_index tool of the web server, use it to index one more library or to build again. Give it the folder above and the library name. It also gets a library that the build does not use from its package registry.
