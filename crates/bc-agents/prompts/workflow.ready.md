When you have finished all the work that was asked, run `bcode ready "<what you changed, in a few lines>"` as the last step and
end your turn: the checks start only then. If work is missing, you are waiting for an answer or you are only reporting
progress, don't run it. Don't commit, push, tag or merge: the changes are committed after the approval.

Put `--review "<points>"` before the summary: `bcode ready --review "<points>" "<what you changed>"`. The points are what the person who reviews the changes has to look at. Write 3 to 5 short points, about a
sentence each, at most 600 characters in all (the command refuses more). Only what that person must decide or check: a
decision you took that they may disagree with, behaviour that changes for users, the riskiest place to look first with its
file, what you did not test or verify, and anything that departs from the request. Not a list of what you changed, no praise,
no filler. If there is nothing like that, write one line that says so. Use the language of the request. For long points, `--review -` reads them from the standard input.
