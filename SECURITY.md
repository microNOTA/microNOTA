# Security policy

## Reporting a vulnerability

**Please report a vulnerability privately, not in a public issue, pull request or discussion.**

Use GitHub's private vulnerability reporting: open the repository's **Security** tab, choose **Report a vulnerability**, and fill
in the form ([direct link](https://github.com/microNOTA/microNOTA/security/advisories/new)). Only you and the maintainer can see
the report. If the link does not show the form, private reporting is not switched on yet: open an issue that says only that you
have a security report and no details, and the maintainer will arrange a private channel.

A good report says:

- what is affected (the firmware version, or the commit, and the board);
- what an attacker needs (the same Wi-Fi network, physical access to the device or its card, a stolen card, a hostile web page);
- how to reproduce it, and what it lets the attacker do;
- whether you have told anyone else.

Please do not put real keys, passwords or recordings in a report.

## What to expect

microNOTA is a hobby project maintained by one person, so there is no service level, but the maintainer will:

- acknowledge a report within about a week;
- say whether they can reproduce it and how serious they think it is;
- fix it, or explain why not, and publish a release and an advisory that credits you, unless you prefer to stay unnamed.

Please give a reasonable time to fix a problem before you tell anyone else. Reports made in good faith are welcome, and nobody will be
taken to task for one.

## Supported versions

Only the latest release receives fixes. The device updates itself over the air from the release's signed images; the
update's signature check is part of what this policy covers.

## What is in scope

The firmware, the device's web page, its API and its MCP server, the update and installer, the encrypted storage of settings and
of the card, and the code and workflows in this repository. Known limits are described in the README: for example, the web page
is plain HTTP on your own network and a page password does not protect against someone who can read that network's traffic.
Reports about problems in a third-party service the device talks to, or in the vendor's board or ESP-IDF itself, belong to
those projects (tell us if microNOTA makes them worse).
