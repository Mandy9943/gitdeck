//! Containers as `docker ps` reports them, grouped by compose project, and the
//! docker command lines for what the Containers panel can do with them.

use serde::Deserialize;

/// One JSON object per line. Labels are read one by one: `{{.Labels}}` joins them
/// with commas that also appear inside values (compose config file lists).
pub const PS_FORMAT: &str = concat!(
    r#"{"id":{{json .ID}},"name":{{json .Names}},"image":{{json .Image}},"#,
    r#""state":{{json .State}},"status":{{json .Status}},"ports":{{json .Ports}},"#,
    r#""project":{{json (.Label "com.docker.compose.project")}}}"#,
);

pub const IMAGES_FORMAT: &str = concat!(
    r#"{"id":{{json .ID}},"repo":{{json .Repository}},"tag":{{json .Tag}},"#,
    r#""size":{{json .Size}},"created":{{json .CreatedSince}}}"#,
);

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Image {
    pub id: String,
    pub repo: String,
    pub tag: String,
    pub size: String,
    pub created: String,
}

impl Image {
    /// `repo:tag`, or the id for an image with no name (`<none>`).
    pub fn reference(&self) -> String {
        if self.repo == "<none>" {
            return self.id.clone();
        }
        match self.tag.as_str() {
            "<none>" | "" => self.repo.clone(),
            tag => format!("{}:{tag}", self.repo),
        }
    }
}

pub fn images_args() -> Vec<String> {
    ["images", "--format", IMAGES_FORMAT]
        .map(String::from)
        .to_vec()
}

pub fn parse_images(output: &str) -> Vec<Image> {
    output
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// Host ports a container publishes (`0.0.0.0:5434->5432/tcp`), each once even when
/// published on IPv4 and IPv6.
pub fn host_ports(ports: &str) -> Vec<u16> {
    let mut found = Vec::new();
    for mapping in ports.split(", ") {
        let Some((host, _)) = mapping.split_once("->") else {
            continue;
        };
        let port = host.rsplit(':').next().and_then(|p| p.parse::<u16>().ok());
        if let Some(port) = port
            && !found.contains(&port)
        {
            found.push(port);
        }
    }
    found
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    #[serde(default)]
    pub ports: String,
    #[serde(default)]
    pub project: String,
}

impl Container {
    pub fn is_running(&self) -> bool {
        self.state == "running"
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The compose project; None for containers started on their own.
    pub project: Option<String>,
    pub containers: Vec<Container>,
}

pub fn ps_args() -> Vec<String> {
    ["ps", "--all", "--no-trunc", "--format", PS_FORMAT]
        .map(String::from)
        .to_vec()
}

/// Lines that do not parse are skipped: a newer docker may add or change a field
/// without hiding every other container.
pub fn parse_ps(output: &str) -> Vec<Container> {
    output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// Compose projects by name, then the containers started on their own, as VS Code
/// lists them; containers by name inside each group.
pub fn group(mut containers: Vec<Container>) -> Vec<Group> {
    containers.sort_by(|a, b| a.name.cmp(&b.name));
    let mut groups: Vec<Group> = Vec::new();
    for c in containers {
        let project = Some(c.project.clone()).filter(|p| !p.is_empty());
        match groups.iter_mut().find(|g| g.project == project) {
            Some(g) => g.containers.push(c),
            None => groups.push(Group {
                project,
                containers: vec![c],
            }),
        }
    }
    groups.sort_by(|a, b| match (&a.project, &b.project) {
        (Some(x), Some(y)) => x.cmp(y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    groups
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
    /// Removes it even while running (`rm -f`); the UI asks first.
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Container(String),
    /// Compose commands by project name work without the compose files at hand.
    Project(String),
    /// `repo:tag` or an id.
    Image(String),
    /// Images no tag points at any more.
    DanglingImages,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "Start",
            Self::Stop => "Stop",
            Self::Restart => "Restart",
            Self::Remove => "Remove",
        }
    }
}

pub fn action_args(action: Action, target: &Target) -> Vec<String> {
    let args: Vec<&str> = match (action, target) {
        (Action::Start, Target::Container(id)) => vec!["start", id],
        (Action::Stop, Target::Container(id)) => vec!["stop", id],
        (Action::Restart, Target::Container(id)) => vec!["restart", id],
        (Action::Remove, Target::Container(id)) => vec!["rm", "--force", "--", id],
        (Action::Start, Target::Project(p)) => vec!["compose", "--project-name", p, "start"],
        (Action::Stop, Target::Project(p)) => vec!["compose", "--project-name", p, "stop"],
        (Action::Restart, Target::Project(p)) => vec!["compose", "--project-name", p, "restart"],
        (Action::Remove, Target::Project(p)) => vec!["compose", "--project-name", p, "down"],
        (Action::Remove, Target::Image(i)) => vec!["image", "rm", "--", i],
        (Action::Remove, Target::DanglingImages) => vec!["image", "prune", "--force"],
        // The panel offers only Remove for images.
        (_, Target::Image(_) | Target::DanglingImages) => vec![],
    };
    args.into_iter().map(String::from).collect()
}

/// The command a terminal tab runs to follow the logs.
pub fn logs_argv(target: &Target) -> Vec<String> {
    let args: Vec<&str> = match target {
        Target::Image(_) | Target::DanglingImages => vec![],
        Target::Container(id) => vec!["docker", "logs", "--follow", "--tail", "500", id],
        Target::Project(p) => vec![
            "docker",
            "compose",
            "--project-name",
            p,
            "logs",
            "--follow",
            "--tail",
            "200",
        ],
    };
    args.into_iter().map(String::from).collect()
}

/// An interactive shell inside a running container: bash when the image has it.
pub fn shell_argv(id: &str) -> Vec<String> {
    let pick = "command -v bash >/dev/null 2>&1 && exec bash || exec sh";
    [
        "docker",
        "exec",
        "--interactive",
        "--tty",
        id,
        "sh",
        "-c",
        pick,
    ]
    .map(String::from)
    .to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PS: &str = concat!(
        r#"{"id":"ef9e","name":"tienda-db","image":"postgres:17-alpine","state":"running","status":"Up 5 hours (healthy)","ports":"0.0.0.0:5434->5432/tcp","project":"tienda"}"#,
        "\n",
        r#"{"id":"5919","name":"urulico-pg","image":"postgres:16-alpine","state":"exited","status":"Exited (0) 22 hours ago","ports":"","project":""}"#,
        "\n",
        "not json from a future docker\n",
        r#"{"id":"aa11","name":"aulas-core","image":"nst-coreaulas-api","state":"exited","status":"Exited (137) 2 weeks ago","ports":"","project":"nst-coreaulas"}"#,
        "\n",
        r#"{"id":"bb22","name":"aulas-postgres","image":"postgres:18-alpine","state":"running","status":"Up 10 hours","ports":"","project":"nst-coreaulas"}"#,
    );

    #[test]
    fn host_ports_are_the_published_ones_once_each() {
        let ports = "0.0.0.0:5434->5432/tcp, [::]:5434->5432/tcp, 0.0.0.0:8080->80/tcp, 9000/tcp";
        assert_eq!(host_ports(ports), [5434, 8080]);
        assert!(host_ports("").is_empty());
    }

    #[test]
    fn reads_images_and_names_them_by_repo_and_tag() {
        let line = r#"{"id":"sha256:fa7e","repo":"postgres","tag":"17-alpine","size":"298MB","created":"5 weeks ago"}"#;
        let dangling = r#"{"id":"sha256:080d","repo":"<none>","tag":"<none>","size":"1GB","created":"2 months ago"}"#;
        let images = parse_images(&format!("{line}\n{dangling}\n"));
        assert_eq!(images[0].reference(), "postgres:17-alpine");
        assert_eq!(
            images[1].reference(),
            "sha256:080d",
            "no name: removed by id"
        );
        assert_eq!(
            action_args(Action::Remove, &Target::Image(images[0].reference())),
            ["image", "rm", "--", "postgres:17-alpine"]
        );
        assert_eq!(
            action_args(Action::Remove, &Target::DanglingImages),
            ["image", "prune", "--force"]
        );
    }

    #[test]
    fn reads_docker_ps_lines_and_skips_what_it_cannot() {
        let containers = parse_ps(PS);
        assert_eq!(containers.len(), 4);
        assert_eq!(containers[0].name, "tienda-db");
        assert_eq!(containers[0].ports, "0.0.0.0:5434->5432/tcp");
        assert!(containers[0].is_running());
        assert!(!containers[1].is_running());
    }

    #[test]
    fn groups_by_compose_project_with_loose_containers_last() {
        let groups = group(parse_ps(PS));
        let names: Vec<Option<&str>> = groups.iter().map(|g| g.project.as_deref()).collect();
        assert_eq!(names, [Some("nst-coreaulas"), Some("tienda"), None]);
        let first: Vec<&str> = groups[0]
            .containers
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(first, ["aulas-core", "aulas-postgres"]);
        assert_eq!(groups[2].containers[0].name, "urulico-pg");
    }

    #[test]
    fn compose_actions_use_the_project_name_and_down_removes() {
        let project = Target::Project("tienda".into());
        assert_eq!(
            action_args(Action::Remove, &project),
            ["compose", "--project-name", "tienda", "down"]
        );
        let one = Target::Container("ef9e".into());
        assert_eq!(
            action_args(Action::Remove, &one),
            ["rm", "--force", "--", "ef9e"]
        );
        assert_eq!(action_args(Action::Stop, &one), ["stop", "ef9e"]);
    }
}
