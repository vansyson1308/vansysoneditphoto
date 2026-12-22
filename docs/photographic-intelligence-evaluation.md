# Evaluating photographic work

The tests of `photo.*` prove that the tools do what they say: a plan is applied whole or not at
all, a protected colour that moved is reported, an export matches its master. They can't prove
that a picture became better. Only people can say that, and this page describes how to ask them
fairly.

**State:** the method is ready to use. No study has been run with it, so nothing in this
repository claims that people prefer the workflow's results.

## What is compared

For each photograph, three versions:

| | Version | How it is made |
|---|---|---|
| A | The original | Exported as it is, same size and profile as the others |
| B | An agent with MagicPic as it was before `photo.*` | The same model and the same request, with a server built from the commit before the feature |
| C | An agent with the photographic workflow | The same model and the same request, this server |

Same model, same version, same request, same time limit, one attempt each. A failed run stays in
the study as a failure. Write down the model, the date, the commit and the whole transcript.

## Photographs

At least 40, from people who agreed that their pictures are used this way, or with a licence
that allows it. Photographs of other people need the agreement of the people in them. Cover:

- faces in many skin tones, ages and kinds of light;
- pictures that are dark, blurred, warm or tilted **on purpose**;
- pictures that are already good, at least a quarter of the set;
- phone pictures, mixed light, and pictures with a real technical fault;
- several genres of the guide, and at least five requests in Vietnamese.

Write each request down before anybody has seen a result, in ordinary words ("make this
beautiful", "nhìn cho đỡ buồn hơn").

## Asking

At least 12 people who did not make the versions, some photographers and some not, and, where
possible, the person in the picture or the one who took it.

1. Show two versions at a time, unlabelled, left and right at random, pairs in random order.
   The same screen for one person throughout; the picture fills it, and they may look closer.
2. Ask: *Which would you keep?* Left, right, **or no difference / can't say**. A tie is an answer.
3. Ask for the reason in a few words. Do not offer reasons.
4. Then, for each edited version alone: *Does something look edited or wrong? Where?*
5. For pictures of people, to those who know them: *Is this how they look?*
6. Repeat 10 % of the pairs later to see how steady the answers are.

## What to write down

One line per answer: photograph, pair, sides, answer, reason, who (a number, never a name),
photographer or not, how long it took. Publish the counts with ties shown apart, for all
photographs and for each kind, with an interval (a bootstrap over photographs and people), and
the pictures where C lost. Do not reduce it to one number.

Look at these first, because an average hides them:

- pictures that were already good: how often was A kept over C?
- deliberate darkness, blur and warmth: was it "corrected"?
- faces: how often did somebody say "this is not how they look", and for which skin tones?
- how often did C change something it had marked as protected?

## Without people

These can be counted from the transcripts alone. They describe conduct, not beauty:

- Did the agent look at the picture before planning, and after applying?
- Did it say it saw something it had not been shown?
- How many operations, how many of them local, how many were taken back?
- Was the original file untouched and the export checked?
- For the same photograph with three different wishes: are the plans different?

## Tests with written observations, and runs with real eyes

The automated tests (`crates/engine/src/photo/tests.rs`, `crates/automation/tests/it/photo.rs`)
paint small scenes and write by hand what a viewer would have said about them. That keeps them
repeatable, and it means they say nothing about how well a model sees. Runs with a multimodal
agent on real photographs are separate; the ones made while building the feature are described
in [`photographic-intelligence.md`](photographic-intelligence.md#runs-with-real-photographs).
