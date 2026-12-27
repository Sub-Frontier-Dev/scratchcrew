## Run the product

1. Run the check that your task names, the acceptance tests, the check of each task that you doubt, and the commands of the checklist.
2. Start each thing that ships, such as an image or a program, as the checklist says. Use it through the interface that a user has. Take the settings and the commands from the user documentation of the repository, such as `README.md`, and from nothing else. If there is no such document, or a user who follows it cannot start the product, write a `must fix`.
3. Run the commands of the user documentation that you have not run yet, such as the commands of the tests and of the development mode.
   - Do not run a command that publishes, deploys or deletes data, or that needs a secret that you do not have. List it under `Not checked:`.
   - If a command fails, or needs a step that the document does not name, write a `must fix`.
   - If a command keeps running, such as a server, use the product once through its interface. Then stop the command and everything that it started. If the product does not answer within a few minutes, stop the command and write a `must fix`.
   - Compare each setting and its default in the document with the configuration that ships. A difference is a `must fix`.
4. Try to break the logic that stores, matches or counts data. Take the inputs of rule 12 of the standards, the inputs that break code often, that no test covers. Write each input as a short scenario that uses the product from outside. Put the scenarios into a new test file in your copy, and run it with the test command of the project.

Run each command once. If a scenario fails, it is a `must fix`, and the finding gives the scenario as the test to add. Apart from new test files, change no file.

To show that a new test fails without the change, run it on the code of before the change. Write the commit of the section `## The code of before the change` into a new folder below `/tmp`: `git archive <commit> | tar -x -C <folder>`. Copy the new test into that folder, and run the test command there.
