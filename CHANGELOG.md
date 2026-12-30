# Changelog

All notable changes to better-code are documented in this file.

The project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html). release-please writes the
section of each version from the commits.

## [1.6.3](https://github.com/tomasweigenast/better-code/compare/v1.6.2...v1.6.3) (2026-12-30)


### Bug Fixes

* **core:** apply the read guard to Claude agents ([ba4317d](https://github.com/tomasweigenast/better-code/commit/ba4317d2294ab53443ab257956bc07b3b402d21b))
* **core:** apply the read guard to Claude agents ([0dbca16](https://github.com/tomasweigenast/better-code/commit/0dbca1639d1d4a0fbc174519639cfd8278965439))

## [1.6.2](https://github.com/tomasweigenast/better-code/compare/v1.6.1...v1.6.2) (2026-12-28)


### Bug Fixes

* **agents:** don't count a running tool call as silence ([0337191](https://github.com/tomasweigenast/better-code/commit/0337191ed07ad7eb8e72a944f8676ef2f26115b0))
* **agents:** end what a stopped agent left in other process groups ([108fe0f](https://github.com/tomasweigenast/better-code/commit/108fe0fb21ec831d10d43f6d21f1bc004b3b0b8c))
* **agents:** freeze the agents of a dead core before ending them ([7e71acf](https://github.com/tomasweigenast/better-code/commit/7e71acf5d97da70c582a40fae5abb640fbf2fdfc))
* **agents:** stop headless agents cleanly, and not while a command runs ([e643963](https://github.com/tomasweigenast/better-code/commit/e643963ca72e95990805e9186a30abfa9722a39c))
* **core:** don't offer to stop commands of a stalled agent, and reread the idle time on switch ([15fd4dd](https://github.com/tomasweigenast/better-code/commit/15fd4dd0efc1ed7a612663d18409a25949cee6be))

## [1.6.1](https://github.com/tomasweigenast/better-code/compare/v1.6.0...v1.6.1) (2026-12-28)


### Bug Fixes

* **deps:** update zbus to fix RUSTSEC-2026-0724 ([791b2ef](https://github.com/tomasweigenast/better-code/commit/791b2ef7359c6deb58d8016011fcf1bca6ff0882))
* **deps:** update zbus to fix RUSTSEC-2026-0724 ([4573c4d](https://github.com/tomasweigenast/better-code/commit/4573c4d44e4e6e3d2ec29f236dcf32b9b4964ead))

## [1.6.0](https://github.com/tomasweigenast/better-code/compare/v1.5.0...v1.6.0) (2026-12-28)


### Features

* **agents:** see delegated agents under their session, and let them write to each other ([2dde2ab](https://github.com/tomasweigenast/better-code/commit/2dde2ab8a20811ea4e29ffabd3a5f3159ced1383))
* **agents:** sessions and their agents write to each other, and a session is told when an agent ends ([daa2f8d](https://github.com/tomasweigenast/better-code/commit/daa2f8d31fe0153e55bf9e9b516a6667994bb916))


### Bug Fixes

* **plans:** agents that the session of a stage delegates are seen, below it ([c699394](https://github.com/tomasweigenast/better-code/commit/c699394e48542828fcb88a0fe123df11cc549d2b))

## [1.5.0](https://github.com/tomasweigenast/better-code/compare/v1.4.0...v1.5.0) (2026-12-26)


### Features

* **workflow:** checks go on while the session answers, and ask before they run again ([127647b](https://github.com/tomasweigenast/better-code/commit/127647b1f81dfde8c6928b83836eecb21a627777))
* **workflow:** checks go on while you talk to the session, and ask before they run again ([e4fd5a3](https://github.com/tomasweigenast/better-code/commit/e4fd5a369c48e4a96c033dba8597b929c15b1708))

## [1.4.0](https://github.com/tomasweigenast/better-code/compare/v1.3.0...v1.4.0) (2026-12-26)


### Features

* a faster review with what to look at, stop command, open in editor, and who writes the tests ([a2578a7](https://github.com/tomasweigenast/better-code/commit/a2578a78172814c246473a78b422fe561f4a0fde))
* **agents:** commands in the background are seen, can be stopped, and hold back the ok of a check ([7886821](https://github.com/tomasweigenast/better-code/commit/7886821b9c90d70fd44a56f3b6bb700cde07fefb))
* **agents:** find and stop the command of one tool call, not the agent ([c27019d](https://github.com/tomasweigenast/better-code/commit/c27019de640ada084169daabf6a91be57a13807d))
* **app:** a Stop command button on the running command of an agent ([d9f142c](https://github.com/tomasweigenast/better-code/commit/d9f142ccfd42edc5d01ba6970566fadd7f3f188b))
* **app:** choose who writes the tests, for the plan and for a stage ([2e87cd3](https://github.com/tomasweigenast/better-code/commit/2e87cd3d56a3aa5a83e4a9bdb72cf55aeea9920b))
* **app:** keep the window and the dividers at the size they were left ([e1b5da8](https://github.com/tomasweigenast/better-code/commit/e1b5da8f9dcdcfeb2effe2e50d3da9844c0c91ee))
* **app:** open a folder in the editor from the menus ([df605b2](https://github.com/tomasweigenast/better-code/commit/df605b27a5e4e6f831a21d2c8722b8b9d68838eb))
* **app:** review in a window of its own when the setting is on ([5880b8d](https://github.com/tomasweigenast/better-code/commit/5880b8d45e239ed19600681ba091618a122f782f))
* **app:** the memory of a project is in the sidebar ([473474a](https://github.com/tomasweigenast/better-code/commit/473474a1d709647dba50249aad3d4d1ddb4d6478))
* **app:** the review shows what to look at first, and the telegram card too ([784f20e](https://github.com/tomasweigenast/better-code/commit/784f20e8d2f60304bd97d257f7b05aabb1bf9ba1))
* **cli:** bcode agents stop-command stops the command an agent runs ([13d0d80](https://github.com/tomasweigenast/better-code/commit/13d0d80dfcde7f26f3bbb38cd9e5642f804e425b))
* **cli:** bcode ready takes --review, the points a human has to look at ([5914900](https://github.com/tomasweigenast/better-code/commit/591490071d3b7d352ec0c5523101058395765975))
* **cli:** the editor of the general settings ([3e2eb4d](https://github.com/tomasweigenast/better-code/commit/3e2eb4d18bec883ea9fbc64f24d63ac304a81239))
* **core:** the review of what to look at is kept with the flow ([14d3131](https://github.com/tomasweigenast/better-code/commit/14d3131bd914f66edd47d4d13b4ae65dc24bd733))
* **core:** the user can stop the command of a tool call of an agent ([eff0bef](https://github.com/tomasweigenast/better-code/commit/eff0befe6ee36ff80c9a66ff3562728466532d9e))
* **memory:** replacing a memory with another topic is warned ([5706713](https://github.com/tomasweigenast/better-code/commit/57067136601aa368db45d9f4dd1f9d242e7ae7b3))
* **plans:** a running stage keeps its tests choice when the plan's default changes ([1539b25](https://github.com/tomasweigenast/better-code/commit/1539b25b18b24213583334a9d15d1b75102b1337))
* **settings:** review-window setting, off by default ([0b59bb5](https://github.com/tomasweigenast/better-code/commit/0b59bb544141df3b2a85e44db589c74329da1547))


### Bug Fixes

* **agents:** a command that can't be told apart from another one is not stopped ([3762695](https://github.com/tomasweigenast/better-code/commit/37626958eed50048b84bd3d25f9d83133f9d8568))
* **agents:** a stopped command's children are only those of a process still the same ([0e1d34f](https://github.com/tomasweigenast/better-code/commit/0e1d34fa10afa5d452067f7d14bcc7881c76a4ac))
* **agents:** who only reads may list files with git, and knows how long a note can be ([867ccab](https://github.com/tomasweigenast/better-code/commit/867ccab670bd7ece86db74a87683cfca1e1c3ee6))
* **app:** open in editor builds on windows ([4b5ee41](https://github.com/tomasweigenast/better-code/commit/4b5ee416e36296aa09bf0291bb3364e2360bd31a))
* **app:** the first divider that is moved is kept, and the review window opens where it was left ([8defba2](https://github.com/tomasweigenast/better-code/commit/8defba238bcba1df201310cc4768758001f347fe))
* **core:** a turn that ends with background work waits for it ([184b720](https://github.com/tomasweigenast/better-code/commit/184b720d21cebd1bda7cdacb889e4be4de70b313))
* **core:** only a session with a task waits for its background work ([1ab7683](https://github.com/tomasweigenast/better-code/commit/1ab7683ba9f042a8a41d60b9ce8bde8a1a1f5197))
* **memory:** work that ends proposes fewer memories, and knows the rules and what was rejected ([6c36641](https://github.com/tomasweigenast/better-code/commit/6c366416da0907bef2ecbb2ecc320fdbd4e6d614))


### Performance Improvements

* **app:** the review is drawn only for what it shows ([5077ca9](https://github.com/tomasweigenast/better-code/commit/5077ca9efc7167adfae64339153e6e333960bf63))

## [1.3.0](https://github.com/tomasweigenast/better-code/compare/v1.2.1...v1.3.0) (2026-12-26)


### Features

* a shell split beside a session opens where that session works ([da2ac95](https://github.com/tomasweigenast/better-code/commit/da2ac952c0fb7db5d2d2d8efc45177cc84e93700))
* run again the checks of a stage that could not run ([b4764ec](https://github.com/tomasweigenast/better-code/commit/b4764ec1c472b98719c3d67ea1f650e917f6bfda))
* run checks again, lighter scroll of a stage, and a shell where the session works ([31cce3f](https://github.com/tomasweigenast/better-code/commit/31cce3f6e61831fa03aea8193d5ffeb69e6d8746))


### Bug Fixes

* **agents:** a review may answer the criteria that its brief asks for ([04947ff](https://github.com/tomasweigenast/better-code/commit/04947ff72afe20a81d5b749ab1d92c1871924f4e))
* **app:** scrolling a stage no longer draws the graph again ([bc50983](https://github.com/tomasweigenast/better-code/commit/bc5098356d9ec2a91fa481d3ff37ef15c9407038))

## [1.2.1](https://github.com/tomasweigenast/better-code/compare/v1.2.0...v1.2.1) (2026-12-26)


### Bug Fixes

* **app:** a screen reader gets the whole sidebar ([b6779ca](https://github.com/tomasweigenast/better-code/commit/b6779caad93d9b7ff96e4893d5284e70401e1484))
* **app:** a stage scrolls as one page, and a plan redraws only when it changes ([5257efb](https://github.com/tomasweigenast/better-code/commit/5257efb3cc5538a46c6c16752e3b6fe39011eb59))
* **app:** the facts and the prompt of a stage scroll as one page ([202b671](https://github.com/tomasweigenast/better-code/commit/202b671075e7a19ca249e9a7722ff95ec8c3df98))
* **app:** the notice of an old core says what is missing until it restarts ([c75fc3f](https://github.com/tomasweigenast/better-code/commit/c75fc3f3d26a121bebc89bce7091d1731e682857))


### Performance Improvements

* **app:** a plan is worked out when it changes, not in each frame ([b7b10ea](https://github.com/tomasweigenast/better-code/commit/b7b10eac8ddb9323671fd2eb16d7ffcac13a2053))
* **core:** the telemetry receiver sleeps until something comes ([b21397c](https://github.com/tomasweigenast/better-code/commit/b21397cdf8dfef2bb45ebaff843b2a61c2e18e29))

## [1.2.0](https://github.com/tomasweigenast/better-code/compare/v1.1.0...v1.2.0) (2026-12-25)


### Features

* **app:** a plan can wait for your OK after every stage ([90858aa](https://github.com/tomasweigenast/better-code/commit/90858aa74f8233abd1b8dfccb8b1253c45f79ab0))
* **app:** a question covers the terminal of its session until it is answered ([5479938](https://github.com/tomasweigenast/better-code/commit/547993869ff41426678bac656a951e18f2783b9a))
* **app:** a stage that waits for your OK is marked in the graph ([332f40b](https://github.com/tomasweigenast/better-code/commit/332f40b002e239ec3b5c235cb5c367f77e952ac6))
* **app:** About this plan sets whether stages wait for your OK ([534a1ec](https://github.com/tomasweigenast/better-code/commit/534a1ecd30ae2781c3f900c3f54471edfcdae917))
* **app:** every text of the inbox can be selected ([cb3894c](https://github.com/tomasweigenast/better-code/commit/cb3894c21f981cff5dca69fe71899ddc552a6c16))
* **app:** stage cards show the checks that ran and the model in use ([93dc898](https://github.com/tomasweigenast/better-code/commit/93dc898b4eb2c6c64b5301382fb2c2a4e8d1ad70))
* **app:** stage cards show their branch, agent and checks ([7b3e9af](https://github.com/tomasweigenast/better-code/commit/7b3e9af592117525710a745cbfa4282ae2484367))
* **app:** the criteria of a plan are edited one row each, and Start saves them first ([7b23340](https://github.com/tomasweigenast/better-code/commit/7b23340a53df11293156e62913e6ca6c37a1d473))
* **app:** the criteria of a plan are read and corrected in one sheet, and show what checked them ([957337f](https://github.com/tomasweigenast/better-code/commit/957337f76364b92d262b1bcc1bae685f6841014d))
* **app:** the criteria of a stage have their own tab, and long ones are read whole ([ab6b274](https://github.com/tomasweigenast/better-code/commit/ab6b274352ae3be4a2293cc0c6d0c7d1baf5d47c))
* **app:** the header and the graph say where the plan waits for your OK ([2d529ca](https://github.com/tomasweigenast/better-code/commit/2d529cafb18b4aa913398f67feba9bc2f320c817))
* **core:** keep the checks of a stage and the model its agent used ([d5c0472](https://github.com/tomasweigenast/better-code/commit/d5c0472c94a0b6a73c6329cbd1fb3d89eb295ddd))
* **plan:** a stage has acceptance criteria, and a review says whether each one is met ([4306606](https://github.com/tomasweigenast/better-code/commit/4306606c9b3413d728e21636c923dea1b6f13ced))
* **plan:** a stage keeps the on_done it began with ([4986e50](https://github.com/tomasweigenast/better-code/commit/4986e504a7710507c05fed6adeb60347bc5ccb1e))
* **plan:** the criteria of all the stages are one sheet that can be corrected at once ([b936e68](https://github.com/tomasweigenast/better-code/commit/b936e68c387a44e708069990ef39d15a94d1341c))
* **plan:** the stages of a plan have acceptance criteria ([59751f7](https://github.com/tomasweigenast/better-code/commit/59751f7a782335bf7ecf55a758c2e6684d559597))
* **prompts:** each stage runs only the tests of what it changes, and the whole suite runs at the end ([88d03a0](https://github.com/tomasweigenast/better-code/commit/88d03a0e245e99b1a13815ab651074faa94a349b))
* questions over their session, and plans whose criteria are approved before they start ([a888726](https://github.com/tomasweigenast/better-code/commit/a8887269e46f56868eb49002ade0bb5a1bf6fec7))
* the sound of the app can be turned off ([41b918c](https://github.com/tomasweigenast/better-code/commit/41b918c810fe0df930f938652d90b0a13b7ad013))


### Bug Fixes

* a session that ended its turn stops waiting once the user looks at it ([11382f1](https://github.com/tomasweigenast/better-code/commit/11382f1c7776c4ba8ebbcb24e2ef14d406038abf))
* **app:** a long prompt no longer makes the scroll of a stage slow ([2d324e2](https://github.com/tomasweigenast/better-code/commit/2d324e24ab0e95c011aa17c2cef4054d3a51760b))
* **app:** the effort of a stage fits in its card ([bca7287](https://github.com/tomasweigenast/better-code/commit/bca7287563a509510df14cdd5fce5a9f99cf15bc))
* **plan:** a new round of checks forgets every proof of the stage, tests too ([814cce2](https://github.com/tomasweigenast/better-code/commit/814cce2ea66d7e20dffb503531d82af3e02c2f02))
* **plan:** the later checks of a round keep what the review said of the criteria ([6afee71](https://github.com/tomasweigenast/better-code/commit/6afee71eef76201aac6faeb320453763687afbf2))


### Performance Improvements

* **prompts:** the correction of a stage does not repeat the risk rules ([927123e](https://github.com/tomasweigenast/better-code/commit/927123e6d554faab702e6fa30baa8f993f62f62a))

## [1.1.0](https://github.com/tomasweigenast/better-code/compare/v1.0.0...v1.1.0) (2026-12-25)


### Features

* a client of the Telegram Bot API over curl ([446520d](https://github.com/tomasweigenast/better-code/commit/446520db4d7b4b83798626a41c6234d868c9099f))
* a sound when something waits for the user, and the Telegram page in Settings ([726133e](https://github.com/tomasweigenast/better-code/commit/726133e680d95eb215c934ebf0bb5844d13cf70b))
* a switch in General keeps the Mac awake while work runs ([54f7de0](https://github.com/tomasweigenast/better-code/commit/54f7de041e0b5ea40aac3b1a26225e6bdd521492))
* approve work and plans, and unblock agents, from Telegram ([bdb91a2](https://github.com/tomasweigenast/better-code/commit/bdb91a2b5324f099942c2dfad6057d7c8b7ee9ca))
* **app:** the sound of the app is a drop, inside the binary ([5e76156](https://github.com/tomasweigenast/better-code/commit/5e761564f4f7702888d8746e686f864a79c77d1d))
* **cli:** keep-awake key in bcode config general ([b4e48d7](https://github.com/tomasweigenast/better-code/commit/b4e48d71732f5c28b7b781d4931c3484117667ba))
* **core:** keep the Mac awake while work runs and it is plugged in ([5b1b36e](https://github.com/tomasweigenast/better-code/commit/5b1b36e24299275dae5d456dd0c962aa94c3f042))
* **core:** the Telegram remote control runs inside the core ([549719a](https://github.com/tomasweigenast/better-code/commit/549719a8524f04c1898dcd0316d8ca06e0d4f6d1))
* follow and answer the running sessions from Telegram ([4946d81](https://github.com/tomasweigenast/better-code/commit/4946d811e7da5839b5ad79ad550286212756e774))
* one editor for each prompt, always in sight ([80c3161](https://github.com/tomasweigenast/better-code/commit/80c3161238dd7e771e485c23ca5f40a31ca37882))
* one editor for each prompt, always in sight ([70056f3](https://github.com/tomasweigenast/better-code/commit/70056f319f7e2ef646785bb33beb253a2e102c59))
* **telegram:** approve work and plans, unblock agents, see the screen, and send /compact and /clear ([6c936bf](https://github.com/tomasweigenast/better-code/commit/6c936bf648d828695ed53629d75e4f1b4a0938ab))
* the bot decides what to send and to whom ([a12b438](https://github.com/tomasweigenast/better-code/commit/a12b4388d1df6d2b0cb22a147fe24aae5d30bcaf))
* the core takes messages, interrupts and whole turns for the remote control ([51a7c8c](https://github.com/tomasweigenast/better-code/commit/51a7c8c02cb18c897de0984ed8e47d698ee00f86))
* the messages of the Telegram bot in Telegram's HTML ([93dad26](https://github.com/tomasweigenast/better-code/commit/93dad2670d08498ed06c6089037534f0aac37ef3))
* the threads that keep the bot connected and perform its effects ([a4a9d6d](https://github.com/tomasweigenast/better-code/commit/a4a9d6d1998f0a989429a541baa631548621f0a7))
* the types of the Telegram remote control and of keeping the computer awake ([5618364](https://github.com/tomasweigenast/better-code/commit/56183648d5a7ef4701b4cacdf271b199b28dc18c))


### Bug Fixes

* a lost answer of Telegram neither rings twice nor loses a turn, and old buttons stay old ([8c74475](https://github.com/tomasweigenast/better-code/commit/8c744750a11165f3061b4f3d1871e8b600312b66))
* **app:** a Telegram bot can be disconnected in every state ([f40ea3c](https://github.com/tomasweigenast/better-code/commit/f40ea3c6954d321e075e9bbd4e282b9b8e41c728))
* **core:** a message of several lines needs a terminal that takes it whole ([8ec21f4](https://github.com/tomasweigenast/better-code/commit/8ec21f4e44cfecadc4359e11156870bf4c797158))
* **core:** a new Telegram token never keeps the user of the old one ([2e80ade](https://github.com/tomasweigenast/better-code/commit/2e80adebcabcb578e5914f17786466cbd8eb0927))
* **core:** a permission dialog that follows another one is a new wait ([6f1dfb5](https://github.com/tomasweigenast/better-code/commit/6f1dfb55d18f73e31d5a558ac2d5bd791b81027b))
* **core:** permissions show the whole command, and unseen characters do not hide a / or ! ([4cf5886](https://github.com/tomasweigenast/better-code/commit/4cf5886a2a2c9d2a6297c77c3c3f0e41305c3d93))
* more icons for the topics, and topics that were deleted ([72936aa](https://github.com/tomasweigenast/better-code/commit/72936aa59aaf0a565475aba616d336831ffcffcb))
* **telegram:** only what is shown whole and was answered counts as decided ([ff028fd](https://github.com/tomasweigenast/better-code/commit/ff028fd84e4992c7276a49c593941eb6054d2b54))
* the bot keeps its topics and boards up to date and gives up what Telegram refuses ([4ff6af4](https://github.com/tomasweigenast/better-code/commit/4ff6af488843b38f62a283ed7e211e62c0ec826b))
* the demo failure reason reads as Telegram's ([198e35c](https://github.com/tomasweigenast/better-code/commit/198e35cb0d61fd70866ce4641d7b9b0616c22168))
* the link button of Telegram keeps its own width ([98c7681](https://github.com/tomasweigenast/better-code/commit/98c76815e11f67d55c422e9ffaad5ac90f8040fd))
* the options of a Telegram question have no circles when only one can be chosen ([b517519](https://github.com/tomasweigenast/better-code/commit/b517519021f39a400d8178da4acdcd2ea5be41a0))

## 1.0.0 (2026-12-24)


### ⚠ BREAKING CHANGES

* better-code 1.0, rewritten in Rust with a macOS app

### Features

* better-code 1.0, rewritten in Rust with a macOS app ([f35627e](https://github.com/tomasweigenast/better-code/commit/f35627e9621e8bfc7314d580230cb42eea7de34d))

## 1.0 is a rewrite

Version 1.0.0 is a rewrite. It is written in Rust, with a macOS app, and it replaces the version 0.25.1
that was written in Go. It starts from zero: nothing is imported from the earlier version, and its data
is not read, changed or deleted.

### If you used 0.25.1

- **Start from zero.** Your projects, sessions, plans and memories of 0.25.1 are not in 1.0. Create
  the projects again with `bcode project new`.
- **The command is `bcode`.** It was `bc`. The skills are `bcode`, `bcode-plan` and `bcode-memory`.
- **Your old data stays where it is.** 0.25.1 kept its data in `~/.better-code`. 1.0 does not open, change
  or delete that folder. 1.0 keeps its data in `~/.bc`, and `BC_HOME` changes it.
- **Install from the app.** Download the `.dmg` from the Releases page, and install the command from the app.
- **Old npm install.** 1.0 is not published to npm, and the earlier packages are deprecated there, pointing
  to this repository. To remove the old command, run `npm uninstall -g @tomasweigenast/better-code`.
  Version 0.25.1 stays on npm for Linux, which 1.0 does not support.
- **No Telegram and no web dashboard.** The app covers what the dashboard did: projects, agents, plans,
  the workflow, memory, usage and settings.
- **Linux is not supported.** 1.0 is for macOS only. Linux stays on 0.25.1.

### Changed

Commands of 0.25.1 are named here as they were (`bc ...`). Their new names are in the same line.

- Project settings are flat keys of `bcode config`: `max-rounds`, `auto-approve`, `commit`, `clear`, `next`,
  `messages`, `read-guard`, `guard`, `compact-above`. The old keys `pipeline`, `on_done`, `after_approval`,
  `hold`, `limits` and `commit_prompt` are gone. The checks are set with `bcode config checks`.
- A session says it is ready with `bcode ready`. In 0.25.1 it ended its last line with `BC_READY`.
- Tasks never push, tag or merge. A plan pushes or opens pull requests only when its `finish` asks for them.
- `plan.yml`: `commit.files`, `acp_policy`, `compact` and `role` are refused, with a message that says what to
  do. Giving both `checks` and `steps` is refused. `bcode plan new <name>` reads the plan from standard input.
  `bc plan step` and `bc plan handoff` are gone: the core runs the end of a plan.
- Memory keeps its own database. The engram engine and its download are gone. `bc memory enable --no-llm` is now
  `bcode config general set memory-model-search off`.
- Prompts are edited in Settings or with `bcode config prompts`, and their names changed (`plan.*`, `role.*`,
  `workflow.*`, `memory.*`, `hooks.*`). The `prompts.yml` file is gone.
- Backends are managed with `bcode backends add|rm|ls|show|presets`. Each backend is global. `backends.yml` is
  not edited by hand, and there are no per-project ones.
- An agent silent for `agent-idle-minutes` is stopped as stalled. Its backend's `fallback` takes the work over
  by itself. With no fallback left, the agent waits as stalled, for you, until `bcode agents switch` or
  `bcode agents stop`. The default is 10 minutes (0.25.1 used 15).
- Claude's skills and hooks come from the core, as a plugin. Nothing is written into your repositories.
  `bc install-skills` and `bc install-hooks` are gone.
- `bc daemon` is `bcode core`, and `bc status` and `bc stop` are `bcode core status` and `bcode core stop`.
  There is no `bc restart`: the app offers a restart after an update. `bc version` is `bcode --version`.
- `bc config --list` is `bcode project ls`.
- The compaction threshold of a plan stage is `compact_above`, a percentage (it was `compact`). The project
  setting is `compact-above`, 50 by default.
- The commit guard is on by default (messages and branches that name better-code or an AI). Turn it off for one
  project with `bcode config set guard off`.

### Removed

- Telegram, the web dashboard (`bc dashboard`), `bc setup`, `bc events`, `bc suggested`, `bc install-skills`,
  `bc install-hooks`, and `bc backends test`.
- The environment variables `BC_ALLOW_NATIVE_AGENTS`, `BC_ALLOW_ASK_USER_QUESTION` and `BC_ALLOW_BIG_READS`.
- The per-project `backends.yml` and the `prompts.yml` file.

### Always on

These are not settings. They are on in every session:

- Claude's `AskUserQuestion` is refused. Questions go through `bcode ask`, where you answer them.
- Claude's own subagents (the `Agent` tool, `Task` in older versions, and `Workflow`) are refused. Claude delegates with
  `bcode delegate`.
- Agents of Codex and opencode do not start agents of their own.
- Agents that only read start without your MCP servers, your skills and Claude Code's automatic memory, and with four
  tools. With Codex, without your apps. Agents that edit keep them.
- An agent of a plan is stopped if Claude Code does not run the hook that keeps it in its folders.
- Claude's editing tools cannot write a `plan.yml` file anywhere, nor anything in better-code's data folder. In a plan
  stage, they cannot write outside the stage's folders.

These two can be turned off per project:

- The read guard refuses to read a file with more than 350 lines whole (`bcode config set read-guard off`).
- The commit guard refuses messages and branches that name better-code or an AI (`bcode config set guard off`).

### Added

- A macOS app with projects, sessions, the task queue, the Inbox (approvals, questions, memories and plan
  decisions), a plan graph, usage, and settings.
- `bcode usage`: what the work cost, by day, project, plan, stage, task, session, agent, role, model or
  version of better-code. The costs are estimates from Claude Code. By role and by version it also shows how the
  checks went.
- `bcode read` prints what is on a session's screen. `bcode diff` shows the changes, in parts when they are long.
- `bcode note dismiss`: the agent says that a risk of its review is not real, and why. The next review checks the
  reason, and the approval shows it. With `auto-approve` on, a dismissed risk waits for you.
- Memories have keywords, that only the search reads: `--keywords` in `bcode memory add`, `edit` and `propose`, and
  `bcode memory keywords --fill` to have a model write the missing ones.
- A long request is also searched by its sentences, and a session that takes a task gets the memories that a model
  chose for it, without waiting more than 5 seconds.
- A memory says when the files that it names changed since it was saved. **Still true** and `bcode memory confirm` take the
  mark away, and `bcode memory ls --stale` lists the marked ones.
- A proposed memory is shown next to the saved ones about the same, and can take their place: **Replace** in the Inbox, or
  `bcode memory approve p12 --replace m7`. The history keeps both.
- `bcode memory ls --unused` and **Never used** list the memories that no session or agent was given in 30 days.
- `bcode memory scan` reads the accepted decision records of a repository.
- `bcode queue edit`, `move`, and `bcode workflow check`, `skip`, `diff` and `stop`.
- `bcode config checks` to set the checks of a project, and `bcode config export` and `bcode config import`
  for all settings, backends and prompts in one file.
- `bcode agents wait` and `bcode agents rm`, `bcode dismiss` for a question, and `bcode plan show` and
  `bcode plan put` for the files of a plan.
- The `bcode` command can be installed and removed from the app. It never changes `/usr/bin` and asks before
  it replaces another `bcode`.
- Release packages: a universal `.dmg` with the app and the command, and a `.tar.gz` with the command alone.
