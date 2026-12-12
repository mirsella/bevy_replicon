//! The server only looks for due signature mappings after something that can make one due.
//! Each test lets the server idle first, so nothing is pending when the event happens.

use bevy::{ecs::entity_disabling::Disabled, prelude::*, state::app::StatesPlugin};
use bevy_replicon::{
    prelude::*,
    shared::server_entity_map::ServerEntityMap,
    test_app::{ServerTestAppExt, TestClientEntity},
};
use serde::{Deserialize, Serialize};
use test_log::test;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        StatesPlugin,
        RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
    ))
    .replicate::<A>()
    .add_visibility_filter::<EntityVisibility>()
    .finish();
    app
}

fn apps() -> (App, App) {
    (app(), app())
}

fn tick_both(server_app: &mut App, client_app1: &mut App, client_app2: &mut App) {
    server_app.update();
    for client_app in [&mut *client_app1, &mut *client_app2] {
        server_app.exchange_with_client(client_app);
        client_app.update();
        server_app.exchange_with_client(client_app);
    }
}

fn idle_both(server_app: &mut App, client_app1: &mut App, client_app2: &mut App) {
    for _ in 0..3 {
        tick_both(server_app, client_app1, client_app2);
    }
}

fn tick(server_app: &mut App, client_app: &mut App) {
    server_app.update();
    server_app.exchange_with_client(client_app);
    client_app.update();
    server_app.exchange_with_client(client_app);
}

fn idle(server_app: &mut App, client_app: &mut App) {
    for _ in 0..3 {
        tick(server_app, client_app);
    }
}

fn mapped(client_app: &App, server_entity: Entity) -> Option<Entity> {
    client_app
        .world()
        .resource::<ServerEntityMap>()
        .to_client()
        .get(&server_entity)
        .copied()
}

#[test]
fn entity_signed_after_idle_ticks() {
    let (mut server_app, mut client_app) = apps();
    server_app.connect_client(&mut client_app);
    idle(&mut server_app, &mut client_app);

    let client_entity = client_app.world_mut().spawn(Signature::from(0)).id();
    let server_entity = server_app
        .world_mut()
        .spawn((Replicated, A, Signature::from(0)))
        .id();
    tick(&mut server_app, &mut client_app);

    assert_eq!(mapped(&client_app, server_entity), Some(client_entity));
}

#[test]
fn signature_inserted_after_idle_ticks() {
    let (mut server_app, mut client_app) = apps();
    server_app.connect_client(&mut client_app);
    let client_entity = client_app.world_mut().spawn(Signature::from(0)).id();
    let server_entity = server_app.world_mut().spawn((Replicated, A)).id();
    idle(&mut server_app, &mut client_app);
    assert!(mapped(&client_app, server_entity).is_some());

    // `Insert<Replicated>` runs before the signature exists, so only the signature's insert can
    // mark the scan.
    let signed = server_app
        .world_mut()
        .spawn((Replicated, A))
        .insert(Signature::from(0))
        .id();
    tick(&mut server_app, &mut client_app);

    assert_eq!(mapped(&client_app, signed), Some(client_entity));
}

#[test]
fn replication_started_after_idle_ticks() {
    let (mut server_app, mut client_app) = apps();
    server_app.connect_client(&mut client_app);
    let client_entity = client_app.world_mut().spawn(Signature::from(0)).id();
    let server_entity = server_app.world_mut().spawn((A, Signature::from(0))).id();
    idle(&mut server_app, &mut client_app);

    server_app
        .world_mut()
        .entity_mut(server_entity)
        .insert(Replicated);
    tick(&mut server_app, &mut client_app);

    assert_eq!(mapped(&client_app, server_entity), Some(client_entity));
}

#[test]
fn signed_entity_spawned_again_after_idle_ticks() {
    let (mut server_app, mut client_app) = apps();
    server_app.connect_client(&mut client_app);
    client_app.world_mut().spawn(Signature::from(0));
    let first = server_app
        .world_mut()
        .spawn((Replicated, A, Signature::from(0)))
        .id();
    idle(&mut server_app, &mut client_app);
    assert!(mapped(&client_app, first).is_some());

    server_app.world_mut().despawn(first);
    idle(&mut server_app, &mut client_app);

    let client_entity = client_app.world_mut().spawn(Signature::from(0)).id();
    let second = server_app
        .world_mut()
        .spawn((Replicated, A, Signature::from(0)))
        .id();
    tick(&mut server_app, &mut client_app);

    assert_eq!(mapped(&client_app, second), Some(client_entity));
}

#[test]
fn client_connected_after_idle_ticks() {
    let (mut server_app, mut client_app) = apps();
    let server_entity = server_app
        .world_mut()
        .spawn((Replicated, A, Signature::from(0)))
        .id();
    // A running server scans once with no client, then idles with nothing pending.
    server_app
        .world_mut()
        .resource_mut::<NextState<ServerState>>()
        .set(ServerState::Running);
    for _ in 0..3 {
        server_app.update();
    }

    let client_entity = client_app.world_mut().spawn(Signature::from(0)).id();
    server_app.connect_client(&mut client_app);
    tick(&mut server_app, &mut client_app);

    assert_eq!(mapped(&client_app, server_entity), Some(client_entity));
}

#[test]
fn client_reconnected_after_idle_ticks() {
    let (mut server_app, mut client_app) = apps();
    server_app.connect_client(&mut client_app);
    let first_copy = client_app.world_mut().spawn(Signature::from(0)).id();
    let server_entity = server_app
        .world_mut()
        .spawn((Replicated, A, Signature::from(0)))
        .id();
    idle(&mut server_app, &mut client_app);
    assert_eq!(mapped(&client_app, server_entity), Some(first_copy));

    server_app.disconnect_client(&mut client_app);
    for _ in 0..3 {
        server_app.update();
        client_app.update();
    }
    client_app.world_mut().despawn(first_copy);
    let client_entity = client_app.world_mut().spawn(Signature::from(0)).id();
    server_app.connect_client(&mut client_app);
    tick(&mut server_app, &mut client_app);

    assert_eq!(mapped(&client_app, server_entity), Some(client_entity));
}

#[test]
fn client_enabled_after_idle_ticks() {
    let (mut server_app, mut client_app) = apps();
    server_app.connect_client(&mut client_app);
    let client = **client_app.world().resource::<TestClientEntity>();
    server_app.world_mut().entity_mut(client).insert(Disabled);
    let client_entity = client_app.world_mut().spawn(Signature::from(0)).id();
    let server_entity = server_app
        .world_mut()
        .spawn((Replicated, A, Signature::from(0)))
        .id();
    idle(&mut server_app, &mut client_app);
    assert_eq!(mapped(&client_app, server_entity), None);

    server_app
        .world_mut()
        .entity_mut(client)
        .remove::<Disabled>();
    tick(&mut server_app, &mut client_app);

    assert_eq!(mapped(&client_app, server_entity), Some(client_entity));
}

#[test]
fn visibility_gained_after_idle_ticks() {
    let (mut server_app, mut client_app) = apps();
    server_app.connect_client(&mut client_app);
    let client_entity = client_app.world_mut().spawn(Signature::from(0)).id();
    let server_entity = server_app
        .world_mut()
        .spawn((Replicated, A, EntityVisibility, Signature::from(0)))
        .id();
    idle(&mut server_app, &mut client_app);
    assert_eq!(mapped(&client_app, server_entity), None);

    let client = **client_app.world().resource::<TestClientEntity>();
    server_app
        .world_mut()
        .entity_mut(client)
        .insert(EntityVisibility);
    tick(&mut server_app, &mut client_app);

    assert_eq!(mapped(&client_app, server_entity), Some(client_entity));
}

#[test]
fn visibility_lost_and_gained_after_idle_ticks() {
    let (mut server_app, mut client_app) = apps();
    server_app.connect_client(&mut client_app);
    let client = **client_app.world().resource::<TestClientEntity>();
    server_app
        .world_mut()
        .entity_mut(client)
        .insert(EntityVisibility);
    client_app.world_mut().spawn(Signature::from(0));
    let server_entity = server_app
        .world_mut()
        .spawn((Replicated, A, EntityVisibility, Signature::from(0)))
        .id();
    idle(&mut server_app, &mut client_app);
    assert!(mapped(&client_app, server_entity).is_some());

    server_app
        .world_mut()
        .entity_mut(client)
        .remove::<EntityVisibility>();
    idle(&mut server_app, &mut client_app);
    assert_eq!(mapped(&client_app, server_entity), None);

    let client_entity = client_app.world_mut().spawn(Signature::from(0)).id();
    server_app
        .world_mut()
        .entity_mut(client)
        .insert(EntityVisibility);
    tick(&mut server_app, &mut client_app);

    assert_eq!(mapped(&client_app, server_entity), Some(client_entity));
}

#[test]
fn dedicated_signature_after_idle_ticks() {
    let (mut server_app, mut client_app1, mut client_app2) = (app(), app(), app());
    server_app.connect_client(&mut client_app1);
    server_app.connect_client(&mut client_app2);
    let client1 = **client_app1.world().resource::<TestClientEntity>();
    idle_both(&mut server_app, &mut client_app1, &mut client_app2);

    let client_entity1 = client_app1.world_mut().spawn(Signature::from(0)).id();
    let client_entity2 = client_app2.world_mut().spawn(Signature::from(0)).id();
    let server_entity = server_app
        .world_mut()
        .spawn((Replicated, A, Signature::from(0).for_client(client1)))
        .id();
    tick_both(&mut server_app, &mut client_app1, &mut client_app2);

    assert_eq!(mapped(&client_app1, server_entity), Some(client_entity1));
    assert_ne!(mapped(&client_app2, server_entity), Some(client_entity2));
    assert!(client_app2.world().get::<A>(client_entity2).is_none());
}

#[test]
fn one_of_two_clients_regains_visibility_after_idle_ticks() {
    let (mut server_app, mut client_app1, mut client_app2) = (app(), app(), app());
    server_app.connect_client(&mut client_app1);
    server_app.connect_client(&mut client_app2);
    let client2 = **client_app2.world().resource::<TestClientEntity>();
    let client_entity1 = client_app1.world_mut().spawn(Signature::from(0)).id();
    let client_entity2 = client_app2.world_mut().spawn(Signature::from(0)).id();
    let server_entity = server_app
        .world_mut()
        .spawn((Replicated, A, EntityVisibility, Signature::from(0)))
        .id();
    idle_both(&mut server_app, &mut client_app1, &mut client_app2);
    assert_eq!(mapped(&client_app1, server_entity), None);
    assert_eq!(mapped(&client_app2, server_entity), None);

    server_app
        .world_mut()
        .entity_mut(client2)
        .insert(EntityVisibility);
    tick_both(&mut server_app, &mut client_app1, &mut client_app2);

    assert_eq!(mapped(&client_app1, server_entity), None);
    assert!(client_app1.world().get::<A>(client_entity1).is_none());
    assert_eq!(mapped(&client_app2, server_entity), Some(client_entity2));
}

#[derive(Component, Deserialize, Serialize)]
struct A;

#[derive(Component)]
#[component(immutable)]
struct EntityVisibility;

impl VisibilityFilter for EntityVisibility {
    type ClientComponent = Self;
    type Scope = Entity;

    fn is_visible(&self, _client: Entity, component: Option<&Self::ClientComponent>) -> bool {
        component.is_some()
    }
}
