# Contributing to Tunevia

[Klik di sini untuk membaca panduan ini dalam Bahasa Indonesia](CONTRIBUTING.id.md)

Thank you for wanting to help! Everyone is welcome here, whether you write code or have never opened GitHub before. You can write in English or Indonesian.

## Reporting a bug

1. Check the [list of issues](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues) to see if someone already reported it. If so, add a comment there.
2. If not, [open a new issue](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues/new/choose) and choose **Bug report**.
3. Tell me what you did, what happened, and what you expected. The video link and the time in the video help a lot.

**Never post your cookies.txt, passwords, or the contents of your Tunevia data folder.** They can give someone else access to your Google account.

## Suggesting an idea

[Open a new issue](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues/new/choose) and choose **Idea**. Tell me what you'd like to do and why it would help you. Tunevia is meant to stay small and light, so I may say no to things NVDA or Windows already do well.

## Changing something small, right in your browser

You can fix a typo or a translation without installing anything:

1. Sign in to GitHub and open the file you want to change.
2. Choose **Edit this file** (the pencil button). GitHub makes your own copy, called a fork.
3. Make your change, then choose **Commit changes** and **Propose changes**.
4. Choose **Create pull request**, and write a sentence about what you changed.

A pull request simply means: "here is my change, would you like to add it?" I'll read it, and I may ask a question or suggest something before I accept it.

## Improving the translation

The Indonesian text is in `locales/id/LC_MESSAGES/messages.po`. Each `msgid` line has the English text, and the `msgstr` line below it has the translation. Change only the `msgstr` line, and keep every `{}`, because Tunevia puts names and numbers there. You don't need to touch `messages.mo`. I create that file from yours.

Want to add a new language? Please open an issue first, because the app needs a few changes for it.

## Changing the code

1. If your change is big, open an issue first so we can talk about it. That way you don't do work for nothing.
2. Fork the repository, and make a new branch for your change.
3. Install [Rust](https://rustup.rs) on Windows, then run these in the project folder:

```powershell
cargo test
cargo build --release
```

4. To try the app, it also needs the files that come with a release. Copy `Tunevia.exe` from `target\release` into an extracted **Windows.zip** of the [latest release](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/releases/latest).
5. Open a pull request. GitHub then builds and tests your change by itself. For your first one, I have to press a button before it starts.

You can't install Rust? Open the pull request anyway, and GitHub will build it for you.

Before you open it, please check that:

- it does one thing, so it's easy to review
- everything works with only the keyboard, and NVDA reads every new control
- new text in the app can be translated
- you tried it in the app itself and not only in the tests

[AGENTS.md](AGENTS.md) explains how the code is organized and which rules it follows. It's written for AI coding tools, and it's just as useful for people. You may use AI tools, as long as you understand and test what you send.

## Licenses

Tunevia uses the [GNU General Public License, version 3 or later](LICENSE). By opening a pull request, you agree that your contribution is shared under the same license, and you confirm that you made it yourself or are allowed to share it. You keep the copyright to your work.

If you add a sound, a library, or code from somewhere else, tell me where it comes from and which license it has. I can't accept it without that.

## Be kind

Be patient and respectful with everyone. People of all ages and levels of experience use Tunevia, and many of them are blind or have low vision. Insults, harassment, and spam will be removed.
