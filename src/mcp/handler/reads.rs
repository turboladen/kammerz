//! The read-only tools: an overview of the open rolls, one roll in full, the
//! catalog lists, and search.

use std::collections::HashMap;

use ::entity::lens_mount;
use kammerz_core::display::{film_stock_label, film_stock_label_of, lens_labels};
use kammerz_core::error::DomainResult;
use kammerz_core::services::{
    camera_service::CameraService, development_service::DevelopmentService,
    film_stock_service::FilmStockService, lab_service::LabService,
    lens_mount_service::LensMountService, lens_service::LensService, roll_service::RollService,
    search_service::SearchService, shot_service::ShotService,
};
use rmcp::{ErrorData as McpError, model::CallToolResult, tool, tool_router};
use sea_orm::DatabaseConnection;
use serde::Serialize;
use serde_json::{Value, json};

use super::{KammerzMcp, Parameters, domain_result, today};
use crate::mcp::{
    resolve,
    schemas::{NoInput, RollInput, SearchInput},
    view::{Day, Labels, RollSummary, day_opt},
};

#[tool_router(router = reads_router, vis = "pub(super)")]
impl KammerzMcp {
    #[tool(
        name = "get_overview",
        description = "Show today's date and every roll that is not done yet, with its camera, \
                       film, phase (badge), shot count and last frame. Rolls come phase by phase, \
                       and within a phase the roll whose own details were edited last comes \
                       first.",
        annotations(read_only_hint = true)
    )]
    async fn get_overview(&self, params: Parameters<NoInput>) -> Result<CallToolResult, McpError> {
        let NoInput {} = tool_input!(params, "get_overview");
        domain_result(overview(&self.db).await)
    }

    #[tool(
        name = "get_roll",
        description = "Show one roll in full: its summary, every shot (frame, date, time, \
                       aperture, shutter speed, lenses, location, notes) and its lab or self \
                       development record. Name the roll by its label.",
        annotations(read_only_hint = true)
    )]
    async fn get_roll(&self, params: Parameters<RollInput>) -> Result<CallToolResult, McpError> {
        let RollInput { roll } = tool_input!(params, "get_roll");
        domain_result(roll_detail(&self.db, &roll).await)
    }

    #[tool(
        name = "list_cameras",
        description = "List every camera, sold ones included, with its name, format, lens mount, \
                       whether it is sold, and its built-in lens if it has one. Duplicate cameras \
                       are told apart by serial number or copy number.",
        annotations(read_only_hint = true)
    )]
    async fn list_cameras(&self, params: Parameters<NoInput>) -> Result<CallToolResult, McpError> {
        let NoInput {} = tool_input!(params, "list_cameras");
        domain_result(cameras(&self.db).await)
    }

    #[tool(
        name = "list_lenses",
        description = "List every lens, sold ones included, with its name, lens mount and whether \
                       it is sold.",
        annotations(read_only_hint = true)
    )]
    async fn list_lenses(&self, params: Parameters<NoInput>) -> Result<CallToolResult, McpError> {
        let NoInput {} = tool_input!(params, "list_lenses");
        domain_result(lenses(&self.db).await)
    }

    #[tool(
        name = "list_film_stocks",
        description = "List every film stock with its name, format and ISO.",
        annotations(read_only_hint = true)
    )]
    async fn list_film_stocks(
        &self,
        params: Parameters<NoInput>,
    ) -> Result<CallToolResult, McpError> {
        let NoInput {} = tool_input!(params, "list_film_stocks");
        domain_result(film_stocks(&self.db).await)
    }

    #[tool(
        name = "list_labs",
        description = "List every lab with its name and location.",
        annotations(read_only_hint = true)
    )]
    async fn list_labs(&self, params: Parameters<NoInput>) -> Result<CallToolResult, McpError> {
        let NoInput {} = tool_input!(params, "list_labs");
        domain_result(labs(&self.db).await)
    }

    #[tool(
        name = "search",
        description = "Search cameras, lenses, film stocks, rolls, shots and labs for some text. \
                       Each hit says which field matched.",
        annotations(read_only_hint = true)
    )]
    async fn search(&self, params: Parameters<SearchInput>) -> Result<CallToolResult, McpError> {
        let SearchInput { query } = tool_input!(params, "search");
        domain_result(search_catalog(&self.db, &query).await)
    }
}

async fn overview(db: &DatabaseConnection) -> DomainResult<Value> {
    let labels = Labels::load(db).await?;
    let mut open: Vec<_> = RollService::list_all_with_details(db)
        .await?
        .into_iter()
        .filter(|roll| !roll.activity().done)
        .collect();
    open.sort_by(|a, b| {
        a.activity()
            .group_key
            .cmp(&b.activity().group_key)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    let rolls: Vec<RollSummary> = open
        .iter()
        .map(|roll| RollSummary::from_details(roll, &labels))
        .collect();
    Ok(json!({ "today": Day::from(today()), "rolls": rolls }))
}

#[derive(Serialize)]
struct ShotView {
    frame: String,
    date: Option<Day>,
    time: Option<String>,
    aperture: Option<String>,
    shutter_speed: Option<String>,
    lenses: Vec<String>,
    location: Option<String>,
    notes: Option<String>,
}

async fn roll_detail(db: &DatabaseConnection, label: &str) -> DomainResult<Value> {
    let roll = resolve::roll_by_label(db, label).await?;
    let labels = Labels::load(db).await?;

    let lens_ids_by_shot = ShotService::get_lenses_for_roll_shots(db, roll.id).await?;
    let shots: Vec<ShotView> = ShotService::list_for_roll(db, roll.id)
        .await?
        .into_iter()
        .map(|shot| ShotView {
            lenses: lens_ids_by_shot
                .iter()
                .filter(|(shot_id, _)| *shot_id == shot.id)
                .filter_map(|(_, lens_id)| labels.lens(*lens_id))
                .collect(),
            date: day_opt(shot.date.as_deref()),
            frame: shot.frame_number,
            time: shot.time,
            aperture: shot.aperture,
            shutter_speed: shot.shutter_speed,
            location: shot.location,
            notes: shot.notes,
        })
        .collect();

    let development =
        if let Some(dev) = DevelopmentService::get_lab_dev_for_roll(db, roll.id).await? {
            let lab = match dev.lab_id {
                Some(id) => LabService::get_by_id(db, id).await?.map(|l| l.name),
                None => None,
            };
            json!({
                "kind": "lab",
                "lab": lab,
                "dropped_off": day_opt(dev.date_dropped_off.as_deref()),
                "expected": day_opt(dev.date_expected.as_deref()),
                "received": day_opt(dev.date_received.as_deref()),
                "negatives_picked_up": day_opt(dev.date_negatives_picked_up.as_deref()),
                "negatives_not_collecting": dev.negatives_not_collecting,
                "cost": dev.cost,
                "notes": dev.notes,
            })
        } else if let Some(dev) = DevelopmentService::get_self_dev_for_roll(db, roll.id).await? {
            json!({
                "kind": "self",
                "processed": day_opt(dev.date_processed.as_deref()),
                "developer": dev.developer,
                "developer_dilution": dev.developer_dilution,
                "fixer": dev.fixer,
                "stop_bath": dev.stop_bath,
                "temperature": dev.temperature,
                "notes": dev.notes,
            })
        } else {
            Value::Null
        };

    Ok(json!({
        "roll": RollSummary::from_details(&roll, &labels),
        "shots": shots,
        "development": development,
    }))
}

#[derive(Serialize)]
struct CameraView {
    label: String,
    format: ::entity::camera::CameraFormat,
    mount: String,
    sold: bool,
    fixed_lens: Option<String>,
}

async fn cameras(db: &DatabaseConnection) -> DomainResult<Vec<CameraView>> {
    let cameras = CameraService::list_all(db).await?;
    let labels = kammerz_core::display::camera_labels(&cameras);
    let lens_labels = lens_labels(&LensService::list_all(db).await?);
    let mounts: HashMap<i32, lens_mount::Model> = LensMountService::list_all(db)
        .await?
        .into_iter()
        .map(|mount| (mount.id, mount))
        .collect();
    Ok(cameras
        .iter()
        .map(|camera| {
            let mount = mounts.get(&camera.lens_mount_id);
            let fixed_lens = mount
                .and_then(|mount| CameraService::fixed_lens_id(camera, mount))
                .and_then(|id| lens_labels.get(&id).cloned());
            CameraView {
                label: labels[&camera.id].clone(),
                format: camera.format.clone(),
                mount: mount.map(|m| m.name.clone()).unwrap_or_default(),
                sold: camera.date_sold.is_some(),
                fixed_lens,
            }
        })
        .collect())
}

#[derive(Serialize)]
struct LensView {
    label: String,
    mount: String,
    sold: bool,
}

async fn lenses(db: &DatabaseConnection) -> DomainResult<Vec<LensView>> {
    let lenses = LensService::list_all(db).await?;
    let labels = lens_labels(&lenses);
    let mounts = mount_names(db).await?;
    Ok(lenses
        .iter()
        .map(|lens| LensView {
            label: labels[&lens.id].clone(),
            mount: mounts.get(&lens.lens_mount_id).cloned().unwrap_or_default(),
            sold: lens.date_sold.is_some(),
        })
        .collect())
}

async fn mount_names(db: &DatabaseConnection) -> DomainResult<HashMap<i32, String>> {
    Ok(LensMountService::list_all(db)
        .await?
        .into_iter()
        .map(|mount| (mount.id, mount.name))
        .collect())
}

#[derive(Serialize)]
struct FilmStockView {
    label: String,
    format: ::entity::film_stock::FilmFormat,
    iso: Option<i32>,
}

async fn film_stocks(db: &DatabaseConnection) -> DomainResult<Vec<FilmStockView>> {
    Ok(FilmStockService::list_all(db)
        .await?
        .into_iter()
        .map(|stock| FilmStockView {
            label: film_stock_label(&stock),
            format: stock.format,
            iso: stock.iso,
        })
        .collect())
}

#[derive(Serialize)]
struct LabView {
    name: String,
    location: Option<String>,
}

async fn labs(db: &DatabaseConnection) -> DomainResult<Vec<LabView>> {
    Ok(LabService::list_all(db)
        .await?
        .into_iter()
        .map(|lab| LabView {
            name: lab.name,
            location: lab.location,
        })
        .collect())
}

#[derive(Serialize)]
struct Hit {
    name: String,
    matched_field: String,
    matched_text: String,
}

async fn search_catalog(db: &DatabaseConnection, query: &str) -> DomainResult<Value> {
    let results = SearchService::search(db, query).await?;
    let labels = Labels::load(db).await?;

    let hit = |name: String, field: String, text: String| Hit {
        name,
        matched_field: field,
        matched_text: text,
    };
    let cameras: Vec<Hit> = results
        .cameras
        .into_iter()
        .map(|c| {
            let name = labels
                .camera(c.id)
                .unwrap_or_else(|| format!("{} {}", c.brand, c.model));
            hit(name, c.match_field, c.match_snippet)
        })
        .collect();
    let lenses: Vec<Hit> = results
        .lenses
        .into_iter()
        .map(|l| {
            let name = labels.lens(l.id).unwrap_or(l.brand);
            hit(name, l.match_field, l.match_snippet)
        })
        .collect();
    let film_stocks: Vec<Hit> = results
        .film_stocks
        .into_iter()
        .map(|s| {
            hit(
                film_stock_label_of(&s.brand, &s.name, &s.format, s.iso),
                s.match_field,
                s.match_snippet,
            )
        })
        .collect();
    let labs: Vec<Hit> = results
        .labs
        .into_iter()
        .map(|l| hit(l.name, l.match_field, l.match_snippet))
        .collect();
    let rolls: Vec<Value> = results
        .rolls
        .into_iter()
        .map(|r| {
            json!({
                "roll": r.roll_id,
                "badge": r.badge,
                "matched_field": r.match_field,
                "matched_text": r.match_snippet,
            })
        })
        .collect();
    let shots: Vec<Value> = results
        .shots
        .into_iter()
        .map(|s| {
            json!({
                "roll": s.roll_id_display,
                "frame": s.frame_number,
                "aperture": s.aperture,
                "location": s.location,
                "matched_field": s.match_field,
                "matched_text": s.match_snippet,
            })
        })
        .collect();

    Ok(json!({
        "cameras": cameras,
        "lenses": lenses,
        "film_stocks": film_stocks,
        "rolls": rolls,
        "shots": shots,
        "labs": labs,
    }))
}
