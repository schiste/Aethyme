//! Building the graph.

use super::*;

impl RepositoryMap {
    /// Fragments-only map build: consume committed per-file fragments
    /// plus overlay producers, then adapt schema nodes into the
    /// engine's compatibility model types.
    pub(super) fn populate_from_fragments(root: &Path) -> Result<Self, String> {
        let canonical_root = root
            .canonicalize()
            .map_err(|err| format!("Failed to canonicalize repo path: {err}"))?;
        let repo_name = canonical_root
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("repo")
            .to_string();
        let root_path = canonical_root.to_string_lossy().to_string();

        // This command reads the graph. Under the DEFAULT deployment graph
        // authority is `disabled` and no fragment store exists, so the old
        // advice -- run `aethyme-graph-index` -- named a step the default
        // posture never asks for and never mentions the posture itself. It
        // also contradicted `aethyme graph status`, which reports the
        // disabled posture as `healthy: true, action required: false`. State
        // the posture and name the two commands that change it.
        let store = FragmentStore::open(root).map_err(|err| {
            format!(
                "open fragment store at {}: {err}. This command reads the graph and no graph fragment store is present. Graph authority is disabled in the default deployment, so this is a posture rather than a fault: `aethyme graph status` reports which posture applies, `aethyme graph refresh` materializes a local store, and `aethyme deploy --repo . --with-graph` enrolls one.",
                root.display()
            )
        })?;
        let fragments = read_all_fragments(&store)?;
        if fragments.is_empty() {
            return Err(format!(
                "fragment store at {} exists but contains no source fragments; populate it with `aethyme graph refresh`",
                root.display()
            ));
        }

        let fragment_files = collect_fragment_files(&fragments);
        let view = FragmentFilesView {
            name: repo_name.clone(),
            root_path: root_path.clone(),
            files: fragment_files
                .values()
                .map(|f| RepoFileView {
                    path: f.path.clone(),
                    language: f.language.clone(),
                    byte_size: f.byte_size,
                    content_hash: f.content_hash.clone(),
                })
                .collect(),
        };
        let ctx = ProducerCtx::with_repo(&store, &view);

        let structure_overlay = StructureProducer.produce(&ctx).map_err(|e| e.to_string())?;
        let structure = structure_overlay.payload();

        let mut top_level_dirs = BTreeSet::new();
        for file in &structure.files {
            if let Some((top, _rest)) = file.path().split_once('/') {
                top_level_dirs.insert(top.to_string());
            }
        }
        let top_level_dirs = top_level_dirs.into_iter().collect::<Vec<_>>();
        let areas: Vec<AreaNode> = top_level_dirs
            .iter()
            .map(|path| AreaNode::new(&repo_name, path, false))
            .collect();
        let mut model_id_by_schema: HashMap<String, String> = HashMap::new();
        let mut directories = Vec::with_capacity(structure.directories.len());
        for d in &structure.directories {
            let directory = DirectoryNode::new(
                &repo_name,
                d.path(),
                compatibility_area_id(&repo_name, d.path(), &top_level_dirs),
            );
            model_id_by_schema.insert(d.id().as_str().to_string(), directory.id.clone());
            directories.push(directory);
        }
        let mut files = Vec::with_capacity(structure.files.len());
        for f in &structure.files {
            let language = optional_language(f.language());
            let generated = is_generated(f.path());
            let role = classify_file_role(f.path(), language.as_deref(), generated);
            let file = FileNode::new(
                &repo_name,
                f.path(),
                language,
                role,
                0,
                f.byte_size(),
                generated,
                compatibility_area_id(&repo_name, f.path(), &top_level_dirs),
            );
            model_id_by_schema.insert(f.id().as_str().to_string(), file.id.clone());
            files.push(file);
        }

        let snapshot = snapshot_from_files(root_path, &files);
        let file_index: HashMap<&str, &FileNode> =
            files.iter().map(|f| (f.path.as_str(), f)).collect();
        // Fragment identities retain their indexing repository name after a
        // checkout moves. Structure overlays use the current checkout name.
        // Translate actual code-file endpoints through the exact indexed path;
        // non-code owners keep their separate Doc/Config projections below.
        for fragment in &fragments {
            for node in fragment.nodes() {
                if let Node::File(file) = node
                    && file.path() == fragment.file_path()
                    && let Some(runtime_file) = file_index.get(file.path())
                {
                    model_id_by_schema
                        .insert(file.id().as_str().to_string(), runtime_file.id.clone());
                }
            }
        }
        let file_id_of = |path: &str| -> String {
            file_index
                .get(path)
                .map(|f| f.id.clone())
                .unwrap_or_else(|| path.to_string())
        };
        let area_of =
            |path: &str| -> Option<String> { file_index.get(path).and_then(|f| f.area_id.clone()) };

        let configs_overlay = ConfigsProducer.produce(&ctx).map_err(|e| e.to_string())?;
        let mut configs = Vec::with_capacity(configs_overlay.payload().files.len());
        for nc in &configs_overlay.payload().files {
            let path = nc.path();
            let config = ConfigNode::new(
                &repo_name,
                &file_id_of(path),
                path,
                &classify_config_type(path),
                area_of(path),
            );
            model_id_by_schema.insert(nc.id().as_str().to_string(), config.id.clone());
            configs.push(config);
        }

        let docs_overlay = DocsProducer.produce(&ctx).map_err(|e| e.to_string())?;
        let mut docs = Vec::with_capacity(docs_overlay.payload().files.len());
        for nc in &docs_overlay.payload().files {
            let path = nc.path();
            let doc = DocNode::new(
                &repo_name,
                &file_id_of(path),
                path,
                leaf_name(path),
                &classify_doc_type(path, ""),
                area_of(path),
            );
            model_id_by_schema.insert(nc.id().as_str().to_string(), doc.id.clone());
            docs.push(doc);
        }

        // Fragment repository names survive relocation, whereas overlay model
        // ids use the current checkout name. Join actual non-code owner ids
        // through their exact indexed path before mapping section endpoints.
        let doc_files_by_path = docs
            .iter()
            .map(|doc| (doc.path.as_str(), doc.id.clone()))
            .collect::<HashMap<_, _>>();
        for fragment in &fragments {
            for node in fragment.nodes() {
                if let Node::NonCodeFile(file) = node
                    && file.path() == fragment.file_path()
                    && let Some(id) = doc_files_by_path.get(file.path())
                {
                    model_id_by_schema.insert(file.id().as_str().to_string(), id.clone());
                }
            }
        }

        // Actual fragment owner identities survive relocation. Map config
        // owners by exact indexed path before translating value endpoints.
        let config_files_by_path = configs
            .iter()
            .map(|config| (config.path.as_str(), config.id.clone()))
            .collect::<HashMap<_, _>>();
        for fragment in &fragments {
            for node in fragment.nodes() {
                if let Node::NonCodeFile(file) = node
                    && file.path() == fragment.file_path()
                    && let Some(id) = config_files_by_path.get(file.path())
                {
                    model_id_by_schema.insert(file.id().as_str().to_string(), id.clone());
                }
            }
        }
        let config_files_by_id = configs
            .iter()
            .map(|config| (config.id.clone(), config.clone()))
            .collect::<HashMap<_, _>>();
        for fragment in &fragments {
            for node in fragment.nodes() {
                let Node::ConfigValue(value) = node else {
                    continue;
                };
                let Some(parent) = model_id_by_schema
                    .get(value.enclosing_non_code_file_id().as_str())
                    .and_then(|id| config_files_by_id.get(id))
                else {
                    continue;
                };
                let mut config = parent.clone();
                config.id = format!("{}#value:{}", parent.id, value.id().hash_suffix());
                config.value = Some(ConfigValueLocation {
                    config_path: value.config_path().to_string(),
                    value_hash: value.value_hash().to_string(),
                    start_line: value.source_range().start_line(),
                    end_line: value.source_range().end_line(),
                });
                model_id_by_schema.insert(value.id().as_str().to_string(), config.id.clone());
                configs.push(config);
            }
        }
        configs.sort();
        configs.dedup();

        // Persist structured documentation sections as distinct Doc nodes.
        // Documents edges originate at section ids; keeping only the file
        // overlay leaves their endpoints unreadable after materialization.
        let doc_files_by_id = docs
            .iter()
            .map(|doc| (doc.id.clone(), doc.clone()))
            .collect::<HashMap<_, _>>();
        for fragment in &fragments {
            for node in fragment.nodes() {
                let Node::DocSection(section) = node else {
                    continue;
                };
                let Some(parent) = model_id_by_schema
                    .get(section.enclosing_non_code_file_id().as_str())
                    .and_then(|id| doc_files_by_id.get(id))
                else {
                    continue;
                };
                let mut doc = parent.clone();
                doc.id = format!("{}#section:{}", parent.id, section.id().hash_suffix());
                doc.title = section.heading().to_string();
                doc.doc_type = "section".into();
                model_id_by_schema.insert(section.id().as_str().to_string(), doc.id.clone());
                docs.push(doc);
            }
        }
        docs.sort();
        docs.dedup();

        let risks_overlay = RisksProducer.produce(&ctx).map_err(|e| e.to_string())?;
        let risk_flags: Vec<RiskFlag> = risks_overlay
            .payload()
            .risks
            .iter()
            .map(|r| {
                RiskFlag::new(
                    r.scope.clone(),
                    convert_risk_area(&r.area),
                    convert_risk_level(&r.level),
                    r.reason.clone(),
                )
            })
            .collect();

        let mut classes = Vec::new();
        for fragment in &fragments {
            let Some(file) = file_index.get(fragment.file_path()) else {
                continue;
            };
            for node in fragment.nodes() {
                if let Some((schema_id, class)) = class_from_schema_node(node, file, &repo_name) {
                    model_id_by_schema.insert(schema_id, class.id.to_string());
                    classes.push(class);
                }
            }
        }
        classes.sort();
        classes.dedup();

        let mut functions = Vec::new();
        for fragment in &fragments {
            let Some(file) = file_index.get(fragment.file_path()) else {
                continue;
            };
            for node in fragment.nodes() {
                if let Some((schema_id, function)) =
                    function_from_schema_node(node, file, &repo_name, &model_id_by_schema)
                {
                    model_id_by_schema.insert(schema_id, function.id.to_string());
                    functions.push(function);
                }
            }
        }
        functions.sort();
        functions.dedup();

        let mut surfaces = Vec::new();
        for fragment in &fragments {
            let Some(file) = file_index.get(fragment.file_path()) else {
                continue;
            };
            for node in fragment.nodes() {
                if let Some((schema_id, surface)) = surface_from_schema_node(node, file) {
                    model_id_by_schema.insert(schema_id, surface.id.to_string());
                    surfaces.push(surface);
                }
            }
        }
        surfaces.sort();
        surfaces.dedup();

        let mut symbols = compatibility_symbols(&classes, &functions);
        let mut unresolved = Vec::new();
        for fragment in &fragments {
            let Some(file) = file_index.get(fragment.file_path()) else {
                continue;
            };
            for node in fragment.nodes() {
                if let Some((schema_id, import_node)) =
                    unresolved_from_schema_node(node, file, &model_id_by_schema)
                {
                    model_id_by_schema.insert(schema_id, import_node.id.to_string());
                    unresolved.push(import_node);
                }
            }
        }
        unresolved.sort();
        unresolved.dedup();

        let mut edges = Vec::new();
        let model_repo_id = format!("repo:{repo_name}");
        edges.extend(structure.edges.iter().map(|edge| {
            schema_edge_to_model_with_repo(
                edge,
                structure.repository.id().as_str(),
                &model_repo_id,
                &model_id_by_schema,
            )
        }));
        edges.extend(compatibility_area_edges(
            &model_repo_id,
            &areas,
            &directories,
            &files,
        ));
        edges.extend(compatibility_overlay_edges(&docs, &configs));
        for fragment in &fragments {
            edges.extend(
                fragment
                    .edges()
                    .iter()
                    .map(|edge| schema_edge_to_model(edge, &model_id_by_schema)),
            );
        }
        edges.sort();
        edges.dedup();
        symbols.sort();
        symbols.dedup();

        let mut map = Self {
            snapshot,
            areas,
            directories,
            files,
            classes,
            functions,
            surfaces,
            docs,
            configs,
            unresolved,
            symbols,
            edges,
            risk_flags,
            graph: NormalizedGraph {
                nodes: Vec::new(),
                edges: Vec::new(),
                annotations: Vec::new(),
            },
            index: OnceLock::new(),
            signals: OnceLock::new(),
        };

        let (graph, _graph_profile) = build_graph_with_profile(&map);
        map.graph = graph;
        Ok(map)
    }
}
