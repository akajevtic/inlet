use std::time::{Duration, Instant};

use crate::hooks::{Agent, Link};
use crate::report::{Kind, Report};

const MOST_SESSIONS: usize = 20;
const MOST_ROWS: usize = 5;
const FORGET_AFTER: Duration = Duration::from_secs(2 * 60 * 60);
const LATE_REPORT: u64 = 15_000_000;
const OLDEST_NEWS: Duration = Duration::from_secs(60);
const SHOW_DONE: Duration = Duration::from_secs(5);
const SHOW_WAITING: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Waiting,
    Working,
    Done,
    Failed,
    Stopped,
}

impl State {
    pub fn news(self) -> &'static str {
        match self {
            Self::Waiting => "Needs you",
            Self::Failed => "Stopped by an error",
            _ => "Done",
        }
    }
}

pub struct Session {
    pub agent: Agent,
    pub project: String,
    pub state: State,
    pub detail: String,
    pub since: Instant,
    id: String,
    time: u64,
    heard: Instant,
}

#[derive(Clone, Debug, PartialEq)]
pub struct News {
    pub project: String,
    pub state: State,
    agent: Agent,
    id: String,
    born: Instant,
    shown: Option<Instant>,
}

pub struct Agents {
    pub links: [Link; 2],
    sessions: Vec<Session>,
    news: Vec<News>,
}

impl Default for Agents {
    fn default() -> Self {
        Self { links: [Link::Off; 2], sessions: Vec::new(), news: Vec::new() }
    }
}

impl Agents {
    pub fn look(&mut self) {
        self.links = Agent::ALL.map(Agent::link);
    }

    pub fn toggle(&mut self, index: usize) {
        let on = self.links[index] != Link::On;
        self.links[index] = Agent::ALL[index].connect(on);
        if !on {
            self.sessions.retain(|session| session.agent != Agent::ALL[index]);
            self.news.retain(|news| news.agent != Agent::ALL[index]);
        }
    }

    pub fn receive(&mut self, report: Report, now: Instant) {
        self.sessions.retain(|session| now.duration_since(session.heard) < FORGET_AFTER);
        let same = |agent: Agent, id: &str| agent == report.agent && id == report.session;
        let known = self.sessions.iter().position(|session| same(session.agent, &session.id));
        if report.kind == Kind::End {
            if let Some(index) = known {
                self.sessions.remove(index);
            }
            let over = |news: &News| news.state == State::Waiting && same(news.agent, &news.id);
            self.news.retain(|news| !over(news));
            return;
        }
        let index = known.unwrap_or_else(|| {
            if self.sessions.len() == MOST_SESSIONS {
                self.sessions.sort_by_key(|session| std::cmp::Reverse(session.heard));
                self.sessions.pop();
            }
            self.sessions.push(Session {
                agent: report.agent,
                project: report.project.clone(),
                state: State::Stopped,
                detail: String::new(),
                since: now,
                id: report.session.clone(),
                time: 0,
                heard: now,
            });
            self.sessions.len() - 1
        });
        let session = &mut self.sessions[index];
        let resting = matches!(session.state, State::Done | State::Failed | State::Stopped);
        let step = matches!(report.kind, Kind::Tool | Kind::Result);
        let grace = if resting && step && session.time > 0 { LATE_REPORT } else { 0 };
        let late = report.time < session.time + grace;
        if late || (report.helper && resting && step && known.is_some()) {
            return;
        }
        session.time = report.time;
        session.heard = now;
        session.project = report.project;
        let state = match report.kind {
            Kind::Prompt | Kind::Tool | Kind::Result => State::Working,
            Kind::Ask => State::Waiting,
            Kind::Done => State::Done,
            Kind::Failed => State::Failed,
            Kind::Stopped | Kind::End => State::Stopped,
        };
        if state != session.state && (state != State::Working || resting) {
            session.since = now;
        }
        let changed = state != session.state || report.kind == Kind::Prompt;
        session.state = state;
        session.detail = report.detail;
        if !changed {
            return;
        }
        self.news.retain(|news| !same(news.agent, &news.id));
        if matches!(state, State::Waiting | State::Done | State::Failed) {
            self.news.push(News {
                project: session.project.clone(),
                state,
                agent: report.agent,
                id: report.session,
                born: now,
                shown: None,
            });
        }
    }

    pub fn news(&mut self, now: Instant) -> Option<&News> {
        self.news.retain(|news| match news.shown {
            Some(shown) => {
                let time = if news.state == State::Waiting { SHOW_WAITING } else { SHOW_DONE };
                now.duration_since(shown) < time
            }
            None => now.duration_since(news.born) < OLDEST_NEWS,
        });
        let rank = |news: &News| (news.state != State::Waiting, news.shown.is_none(), news.born);
        let first = self.news.iter_mut().min_by_key(|news| rank(news))?;
        first.shown.get_or_insert(now);
        Some(first)
    }

    pub fn seen(&mut self) {
        self.news.clear();
    }

    pub fn rows(&self) -> Vec<&Session> {
        let mut rows: Vec<_> = self.sessions.iter().collect();
        let rank = |state| match state {
            State::Waiting => 0,
            State::Working => 1,
            _ => 2,
        };
        rows.sort_by_key(|session| (rank(session.state), std::cmp::Reverse(session.heard)));
        rows.truncate(MOST_ROWS);
        rows
    }
}

pub fn age(time: Duration) -> String {
    match time.as_secs() {
        seconds @ 0..60 => format!("{seconds} s"),
        seconds @ 60..3600 => format!("{} min", seconds / 60),
        seconds => format!("{} h", seconds / 3600),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 10_000_000;

    fn report(kind: Kind, session: &str, second: u64) -> Report {
        Report {
            agent: Agent::Claude,
            kind,
            helper: false,
            time: second * SECOND,
            session: session.into(),
            project: session.to_uppercase(),
            detail: format!("{kind:?}"),
        }
    }

    fn state(agents: &Agents) -> State {
        agents.rows()[0].state
    }

    #[test]
    fn a_turn_ends_with_short_news() {
        let (mut agents, now) = (Agents::default(), Instant::now());
        agents.receive(report(Kind::Prompt, "a", 1), now);
        agents.receive(report(Kind::Tool, "a", 5), now);
        assert_eq!(state(&agents), State::Working);
        assert_eq!(agents.news(now), None);
        agents.receive(report(Kind::Done, "a", 9), now);
        let news = agents.news(now).unwrap();
        assert_eq!((news.project.as_str(), news.state), ("A", State::Done));
        assert!(agents.news(now + SHOW_DONE / 2).is_some());
        assert_eq!(agents.news(now + SHOW_DONE), None);
        assert_eq!(state(&agents), State::Done);
    }

    #[test]
    fn waiting_news_go_first_and_end_with_the_answer() {
        let (mut agents, now) = (Agents::default(), Instant::now());
        agents.receive(report(Kind::Done, "a", 1), now);
        assert_eq!(agents.news(now).unwrap().state, State::Done);
        agents.receive(report(Kind::Ask, "b", 2), now);
        agents.receive(report(Kind::Ask, "b", 3), now);
        assert_eq!(agents.news(now).unwrap().state, State::Waiting);
        assert!(agents.news(now + SHOW_DONE / 2).is_some());
        agents.receive(report(Kind::Result, "b", 4), now);
        assert_eq!(agents.news(now).unwrap().state, State::Done);
        assert_eq!(agents.rows()[0].project, "B");
    }

    #[test]
    fn reports_that_arrive_late_do_not_wake_a_finished_turn() {
        let (mut agents, now) = (Agents::default(), Instant::now());
        agents.receive(report(Kind::Prompt, "a", 1), now);
        agents.receive(report(Kind::Done, "a", 10), now);
        agents.receive(report(Kind::Result, "a", 9), now);
        agents.receive(report(Kind::Tool, "a", 11), now);
        assert_eq!(state(&agents), State::Done);
        agents.receive(Report { helper: true, ..report(Kind::Tool, "a", 30) }, now);
        assert_eq!(state(&agents), State::Done);
        agents.receive(report(Kind::Prompt, "a", 11), now);
        assert_eq!(state(&agents), State::Working);
        agents.receive(report(Kind::Done, "a", 12), now);
        agents.receive(report(Kind::Tool, "a", 40), now);
        assert_eq!(state(&agents), State::Working);
    }

    #[test]
    fn a_session_seen_for_the_first_time_can_be_in_the_middle() {
        let (mut agents, now) = (Agents::default(), Instant::now());
        agents.receive(report(Kind::Tool, "a", 1), now);
        assert_eq!(state(&agents), State::Working);
    }

    #[test]
    fn an_interrupted_or_closed_session_makes_no_news() {
        let (mut agents, now) = (Agents::default(), Instant::now());
        agents.receive(report(Kind::Prompt, "a", 1), now);
        agents.receive(report(Kind::Stopped, "a", 2), now);
        assert_eq!(state(&agents), State::Stopped);
        agents.receive(report(Kind::Ask, "b", 3), now);
        agents.receive(report(Kind::End, "b", 4), now);
        assert_eq!(agents.news(now), None);
        assert_eq!(agents.rows().len(), 1);
    }

    #[test]
    fn a_session_that_closes_after_its_answer_is_still_announced() {
        let (mut agents, now) = (Agents::default(), Instant::now());
        agents.receive(report(Kind::Done, "a", 1), now);
        agents.receive(report(Kind::End, "a", 2), now);
        assert_eq!(agents.news(now).unwrap().state, State::Done);
        assert!(agents.rows().is_empty());
    }

    #[test]
    fn old_news_and_sessions_are_dropped() {
        let (mut agents, now) = (Agents::default(), Instant::now());
        for index in 0..30 {
            agents.receive(report(Kind::Done, &format!("s{index}"), index), now);
        }
        assert_eq!((agents.sessions.len(), agents.rows().len()), (MOST_SESSIONS, MOST_ROWS));
        assert_eq!(agents.news(now + OLDEST_NEWS), None);
        agents.receive(report(Kind::Prompt, "new", 99), now + FORGET_AFTER);
        assert_eq!(agents.sessions.len(), 1);
    }

    #[test]
    fn ages_are_short() {
        let text = |seconds| age(Duration::from_secs(seconds));
        assert_eq!([text(5), text(59), text(60), text(7300)], ["5 s", "59 s", "1 min", "2 h"]);
    }
}
