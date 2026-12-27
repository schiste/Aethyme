//! Building the resolver over a tree.

use super::*;

mod dispatch;
mod node;
mod other;
mod probe;

impl<'a> Resolver<'a> {
    pub(in crate::import_map) fn new(
        index: HashMap<Cow<'a, str>, u32>,
        configs: &HashMap<String, Vec<u8>>,
        options: &BuildOptions,
        ts_directories: &HashSet<&str>,
        (files, clock): (&[MapFile], &'a LangClock),
    ) -> Self {
        let mut ts_configs: Vec<TsConfig> = Vec::new();
        let mut packages: HashMap<String, Package> = HashMap::new();
        let mut loader = TsConfigLoader::new(configs);
        let mut paths: Vec<&String> = configs.keys().collect();
        paths.sort();
        for path in paths {
            let name = file_name(path);
            if name == "package.json" {
                if let Some((package_name, package)) = parse_package(path, &configs[path]) {
                    packages.entry(package_name).or_insert(package);
                }
            } else if matches!(name, "Cargo.toml" | "composer.json") {
                continue;
            } else if let Some(config) = loader.load(path) {
                ts_configs.push(config);
            }
        }
        // Configs per directory, then each directory's ancestor chain.
        let mut by_dir: HashMap<&str, Vec<usize>> = HashMap::new();
        for (position, config) in ts_configs.iter().enumerate() {
            by_dir
                .entry(config.dir.as_str())
                .or_default()
                .push(position);
        }
        let mut ts_chain: HashMap<String, Vec<usize>> = HashMap::new();
        for directory in ts_directories {
            let mut chain = Vec::new();
            let mut current: &str = directory;
            loop {
                if let Some(found) = by_dir.get(current) {
                    chain.extend(found);
                }
                if current.is_empty() {
                    break;
                }
                current = dirname(current);
            }
            ts_chain.insert((*directory).to_string(), chain);
        }

        let mut python_global_roots: Vec<String> = vec![String::new()];
        let mut python_conftest_roots: Vec<String> = Vec::new();
        for path in index.keys() {
            if !is_python_root_marker(path) {
                continue;
            }
            let directory = dirname(path).to_string();
            if file_name(path) == "conftest.py" {
                python_conftest_roots.push(directory);
            } else {
                python_global_roots.push(directory.clone());
                python_global_roots.push(join(&directory, "src"));
            }
        }
        python_global_roots.extend(options.python_roots.iter().cloned());
        python_global_roots.sort();
        python_global_roots.dedup();
        python_conftest_roots.sort();
        python_conftest_roots.dedup();
        let lookup = |path: &str| index.get(path).copied();
        let rust = clock.time(Lang::Rust, || RustModel::build(configs, &lookup, files));
        let php = clock.time(Lang::Php, || PhpModel::build(configs));
        Self {
            index,
            ts_chain,
            ts_configs,
            packages,
            python_global_roots,
            python_conftest_roots,
            rust,
            php,
            clock,
        }
    }
}
