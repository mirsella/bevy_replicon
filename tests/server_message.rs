use bevy::{ecs::entity::MapEntities, prelude::*, state::app::StatesPlugin, time::TimePlugin};
use bevy_replicon::{
    client::ServerUpdateTick,
    prelude::*,
    server::server_tick::ServerTick,
    shared::{backend::channels::ServerChannel, server_entity_map::ServerEntityMap},
    test_app::{ServerTestAppExt, TestClientEntity},
};
use serde::{Deserialize, Serialize};
use test_log::test;

#[test]
fn regular() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .finish();
    }

    server_app.connect_client(&mut client_app);

    let client = **client_app.world().resource::<TestClientEntity>();
    for (targets, messages_count) in [
        (SendTargets::All, 1),
        (SendTargets::Single(ClientId::Server), 0),
        (SendTargets::Single(client.into()), 1),
        (SendTargets::AllExcept(ClientId::Server), 1),
        (SendTargets::AllExcept(client.into()), 0),
    ] {
        server_app.world_mut().write_message(ToClients {
            targets,
            message: Test,
        });

        server_app.update();
        server_app.exchange_with_client(&mut client_app);
        client_app.update();
        server_app.exchange_with_client(&mut client_app);

        let mut messages = client_app.world_mut().resource_mut::<Messages<Test>>();
        assert_eq!(
            messages.drain().count(),
            messages_count,
            "message should be received {messages_count} times for {targets:?}"
        );
    }
}

#[test]
fn mapped() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_mapped_server_message::<WithEntity>(Channel::Ordered)
        .finish();
    }

    server_app.connect_client(&mut client_app);

    let server_entity = server_app.world_mut().spawn(Replicated).id();

    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: WithEntity(server_entity),
    });

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();

    let client_entity = *client_app
        .world()
        .resource::<ServerEntityMap>()
        .to_client()
        .get(&server_entity)
        .unwrap();

    let mapped_entities: Vec<_> = client_app
        .world_mut()
        .resource_mut::<Messages<WithEntity>>()
        .drain()
        .map(|m| m.0)
        .collect();
    assert_eq!(mapped_entities, [client_entity]);
}

#[test]
fn without_plugins() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    server_app
        .add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins
                .build()
                .set(ServerPlugin::new(PostUpdate))
                .disable::<ClientPlugin>()
                .disable::<ClientMessagePlugin>(),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .finish();
    client_app
        .add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins
                .build()
                .disable::<ServerPlugin>()
                .disable::<ServerMessagePlugin>(),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .finish();

    server_app.connect_client(&mut client_app);

    let client = **client_app.world().resource::<TestClientEntity>();
    for (targets, messages_count) in [
        (SendTargets::All, 1),
        (SendTargets::Single(ClientId::Server), 0),
        (SendTargets::Single(client.into()), 1),
        (SendTargets::AllExcept(ClientId::Server), 1),
        (SendTargets::AllExcept(client.into()), 0),
    ] {
        server_app.world_mut().write_message(ToClients {
            targets,
            message: Test,
        });

        server_app.update();
        server_app.exchange_with_client(&mut client_app);
        client_app.update();
        server_app.exchange_with_client(&mut client_app);

        let mut messages = client_app.world_mut().resource_mut::<Messages<Test>>();
        assert_eq!(
            messages.drain().count(),
            messages_count,
            "message should be received {messages_count} times for {targets:?}"
        );
    }
}

#[test]
fn idle_message_types_stay_unchanged() {
    let mut app = App::new();
    app.add_plugins((
        TimePlugin,
        StatesPlugin,
        RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
    ))
    .add_server_message::<Test>(Channel::Ordered)
    .finish();

    for _ in 0..3 {
        app.update();
    }
    let changed = |app: &App| {
        let world = app.world();
        (
            world
                .get_resource_change_ticks::<Messages<Test>>()
                .unwrap()
                .changed,
            world
                .get_resource_change_ticks::<Messages<ToClients<Test>>>()
                .unwrap()
                .changed,
        )
    };
    let before = changed(&app);
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(
        changed(&app),
        before,
        "local sending should leave message types with nothing queued untouched"
    );
}

#[test]
fn replaced_buffer_is_sent() {
    fn filled() -> Messages<ToClients<Test>> {
        let mut messages = Messages::default();
        messages.write(ToClients {
            targets: SendTargets::All,
            message: Test,
        });
        messages
    }
    let replacements: [fn(&mut World); 2] = [
        |world| world.insert_resource(filled()),
        |world| *world.resource_mut::<Messages<ToClients<Test>>>() = filled(),
    ];

    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .finish();
    }

    server_app.connect_client(&mut client_app);

    for replace in replacements {
        for _ in 0..3 {
            server_app.update();
            server_app.exchange_with_client(&mut client_app);
            client_app.update();
            server_app.exchange_with_client(&mut client_app);
        }

        replace(server_app.world_mut());

        let mut received = 0;
        for _ in 0..3 {
            server_app.update();
            server_app.exchange_with_client(&mut client_app);
            client_app.update();
            server_app.exchange_with_client(&mut client_app);

            let mut messages = client_app.world_mut().resource_mut::<Messages<Test>>();
            received += messages.drain().count();
        }
        assert_eq!(received, 1, "message should arrive exactly once");
    }
}

#[test]
fn mapped_with_despawn() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_mapped_server_message::<WithEntity>(Channel::Ordered)
        .finish();
    }

    server_app.connect_client(&mut client_app);

    let replicated = server_app.world_mut().spawn(Replicated).id();
    let remaining = server_app.world_mut().spawn(Replicated).id();

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();
    server_app.exchange_with_client(&mut client_app);

    // One entity the client knows and one that never lives through a tick.
    let short_lived = server_app.world_mut().spawn(Replicated).id();
    for entity in [replicated, short_lived, remaining] {
        server_app.world_mut().write_message(ToClients {
            targets: SendTargets::All,
            message: WithEntity(entity),
        });
    }
    server_app.world_mut().despawn(replicated);
    server_app.world_mut().despawn(short_lived);

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();

    let client_entity = *client_app
        .world()
        .resource::<ServerEntityMap>()
        .to_client()
        .get(&remaining)
        .unwrap();

    let mapped_entities: Vec<_> = client_app
        .world_mut()
        .resource_mut::<Messages<WithEntity>>()
        .drain()
        .map(|m| m.0)
        .collect();
    assert_eq!(
        mapped_entities,
        [client_entity],
        "only messages naming a living entity should arrive"
    );
}

#[test]
fn mapped_before_spawn_arrives() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_mapped_server_message::<WithEntity>(Channel::Ordered)
        .finish();
    }

    server_app.connect_client(&mut client_app);

    let entity = server_app.world_mut().spawn(Replicated).id();
    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: WithEntity(entity),
    });
    server_app.update();

    // Channels keep no order between each other, so the spawn may arrive after the message.
    let mut spawn = Vec::new();
    server_app
        .world_mut()
        .resource_mut::<ServerMessages>()
        .retain_sent(|(_, channel, message)| {
            let is_spawn = *channel == usize::from(ServerChannel::Updates);
            if is_spawn {
                spawn.push(message.clone());
            }
            !is_spawn
        });
    assert_eq!(spawn.len(), 1);

    server_app.exchange_with_client(&mut client_app);
    client_app.update();
    let messages = client_app.world().resource::<Messages<WithEntity>>();
    assert!(messages.is_empty(), "message should wait for its entity");

    client_app
        .world_mut()
        .resource_mut::<ClientMessages>()
        .insert_received(ServerChannel::Updates, spawn.remove(0));
    client_app.update();

    let messages = client_app.world().resource::<Messages<WithEntity>>();
    assert_eq!(messages.len(), 1);
}

#[test]
fn client_leaves_before_send() {
    let mut server_app = App::new();
    let mut leaving_app = App::new();
    let mut staying_app = App::new();
    for app in [&mut server_app, &mut leaving_app, &mut staying_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .finish();
    }

    server_app.connect_client(&mut leaving_app);
    server_app.connect_client(&mut staying_app);

    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: Test,
    });
    let leaving = **leaving_app.world().resource::<TestClientEntity>();
    let staying = **staying_app.world().resource::<TestClientEntity>();
    server_app.disconnect_client(&mut leaving_app);

    let recipients: Vec<_> = server_app
        .world()
        .resource::<ServerMessages>()
        .iter_sent()
        .map(|(client, ..)| client)
        .collect();
    assert!(!recipients.contains(&leaving));
    assert!(recipients.contains(&staying));

    server_app.exchange_with_client(&mut staying_app);
    staying_app.update();
    let messages = staying_app.world().resource::<Messages<Test>>();
    assert_eq!(messages.len(), 1);
}

#[test]
fn client_leaves_idle_message_types_unchanged() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .finish();
    }

    server_app.connect_client(&mut client_app);
    for _ in 0..3 {
        server_app.update();
        server_app.exchange_with_client(&mut client_app);
        client_app.update();
    }

    let changed = |app: &App| {
        app.world()
            .get_resource_change_ticks::<Messages<Test>>()
            .unwrap()
            .changed
    };
    let before = changed(&client_app);
    for _ in 0..3 {
        server_app.update();
        server_app.exchange_with_client(&mut client_app);
        client_app.update();
    }
    assert_eq!(
        changed(&client_app),
        before,
        "receiving should leave message types with nothing received or queued untouched"
    );

    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: Test,
    });
    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();

    let messages = client_app.world().resource::<Messages<Test>>();
    assert_eq!(messages.len(), 1);
}

#[test]
fn local_sending() {
    let mut app = App::new();
    app.add_plugins((
        TimePlugin,
        StatesPlugin,
        RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
    ))
    .add_server_message::<Test>(Channel::Ordered)
    .finish();

    const CLIENT_ENTITY: Entity = Entity::from_raw_u32(1).unwrap();
    const PLACEHOLDER_CLIENT_ID: ClientId = ClientId::Client(CLIENT_ENTITY);
    for (targets, messages_count) in [
        (SendTargets::All, 1),
        (SendTargets::Single(ClientId::Server), 1),
        (SendTargets::Single(PLACEHOLDER_CLIENT_ID), 0),
        (SendTargets::AllExcept(ClientId::Server), 0),
        (SendTargets::AllExcept(PLACEHOLDER_CLIENT_ID), 1),
    ] {
        app.world_mut().write_message(ToClients {
            targets,
            message: Test,
        });

        app.update();

        let server_messages = app.world().resource::<Messages<ToClients<Test>>>();
        assert!(server_messages.is_empty());

        let mut messages = app.world_mut().resource_mut::<Messages<Test>>();
        assert_eq!(
            messages.drain().count(),
            messages_count,
            "message should be received {messages_count} times for {targets:?}"
        );
    }
}

#[test]
fn server_buffering() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((MinimalPlugins, StatesPlugin, RepliconPlugins))
            .add_server_message::<Test>(Channel::Ordered)
            .finish();
    }

    server_app.connect_client(&mut client_app);

    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: Test,
    });

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();
    server_app.exchange_with_client(&mut client_app);

    let messages = client_app.world().resource::<Messages<Test>>();
    assert!(messages.is_empty(), "message should be buffered on server");

    // Trigger replication.
    server_app
        .world_mut()
        .resource_mut::<ServerTick>()
        .increment();

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();
    server_app.exchange_with_client(&mut client_app);

    let messages = client_app.world().resource::<Messages<Test>>();
    assert_eq!(messages.len(), 1);
}

#[test]
fn client_queue() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .finish();
    }

    server_app.connect_client(&mut client_app);

    // Spawn entity to trigger world change.
    server_app.world_mut().spawn(Replicated);

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();
    server_app.exchange_with_client(&mut client_app);

    // Artificially reset the update tick to force the next received message to be queued.
    let mut update_tick = client_app.world_mut().resource_mut::<ServerUpdateTick>();
    let previous_tick = *update_tick;
    *update_tick = Default::default();
    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: Test,
    });

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();

    let messages = client_app.world().resource::<Messages<Test>>();
    assert!(messages.is_empty());

    // Restore the update tick to receive the message.
    *client_app.world_mut().resource_mut::<ServerUpdateTick>() = previous_tick;

    client_app.update();

    let messages = client_app.world().resource::<Messages<Test>>();
    assert_eq!(messages.len(), 1);
}

#[test]
fn client_queue_and_mapping() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_mapped_server_message::<WithEntity>(Channel::Ordered)
        .finish();
    }

    server_app.connect_client(&mut client_app);

    // Spawn an entity to trigger world change.
    let server_entity = server_app.world_mut().spawn(Replicated).id();

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();
    server_app.exchange_with_client(&mut client_app);

    // Artificially reset the update tick to force the next received message to be queued.
    let mut update_tick = client_app.world_mut().resource_mut::<ServerUpdateTick>();
    let previous_tick = *update_tick;
    *update_tick = Default::default();
    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: WithEntity(server_entity),
    });

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();

    let messages = client_app.world().resource::<Messages<WithEntity>>();
    assert!(messages.is_empty());

    // Restore the update tick to receive the message.
    *client_app.world_mut().resource_mut::<ServerUpdateTick>() = previous_tick;

    client_app.update();

    let client_entity = *client_app
        .world()
        .resource::<ServerEntityMap>()
        .to_client()
        .get(&server_entity)
        .unwrap();

    let mapped_entities: Vec<_> = client_app
        .world_mut()
        .resource_mut::<Messages<WithEntity>>()
        .drain()
        .map(|m| m.0)
        .collect();
    assert_eq!(mapped_entities, [client_entity]);
}

#[test]
fn multiple_client_queues() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .add_server_message::<WithEntity>(Channel::Ordered) // Use as a regular message with a different serialization size.
        .finish();
    }

    server_app.connect_client(&mut client_app);

    // Spawn entity to trigger world change.
    server_app.world_mut().spawn(Replicated);

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();
    server_app.exchange_with_client(&mut client_app);

    // Artificially reset the update tick to force the next received message to be queued.
    let mut update_tick = client_app.world_mut().resource_mut::<ServerUpdateTick>();
    let previous_tick = *update_tick;
    *update_tick = Default::default();
    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: Test,
    });
    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: WithEntity(Entity::PLACEHOLDER),
    });

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();

    let messages = client_app.world().resource::<Messages<Test>>();
    assert!(messages.is_empty());

    let mapped_messages = client_app.world().resource::<Messages<WithEntity>>();
    assert!(mapped_messages.is_empty());

    // Restore the update tick to receive the message.
    *client_app.world_mut().resource_mut::<ServerUpdateTick>() = previous_tick;

    client_app.update();

    let messages = client_app.world().resource::<Messages<Test>>();
    assert_eq!(messages.len(), 1);

    let mapped_messages = client_app.world().resource::<Messages<WithEntity>>();
    assert_eq!(mapped_messages.len(), 1);
}

#[test]
fn independent() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .add_server_message::<Independent>(Channel::Ordered)
        .make_message_independent::<Independent>()
        .finish();
    }

    server_app.connect_client(&mut client_app);

    // Spawn entity to trigger world change.
    server_app.world_mut().spawn(Replicated);

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();
    server_app.exchange_with_client(&mut client_app);

    // Artificially reset the update tick.
    // Normal messages would be queued and not triggered yet,
    // but our independent message should be triggered immediately.
    *client_app.world_mut().resource_mut::<ServerUpdateTick>() = Default::default();

    let client = **client_app.world().resource::<TestClientEntity>();
    for (targets, messages_count) in [
        (SendTargets::All, 1),
        (SendTargets::Single(ClientId::Server), 0),
        (SendTargets::Single(client.into()), 1),
        (SendTargets::AllExcept(ClientId::Server), 1),
        (SendTargets::AllExcept(client.into()), 0),
    ] {
        server_app.world_mut().write_message(ToClients {
            targets,
            message: Test,
        });
        server_app.world_mut().write_message(ToClients {
            targets,
            message: Independent,
        });

        server_app.update();
        server_app.exchange_with_client(&mut client_app);
        client_app.update();
        server_app.exchange_with_client(&mut client_app);

        let messages = client_app.world().resource::<Messages<Test>>();
        assert!(messages.is_empty());

        // Message should have already been triggered, even without resetting the tick,
        // since it's independent.
        let mut independent_messages = client_app
            .world_mut()
            .resource_mut::<Messages<Independent>>();
        assert_eq!(
            independent_messages.drain().count(),
            messages_count,
            "message should be received {messages_count} times for {targets:?}"
        );
    }
}

#[test]
fn before_started_replication() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins
                .set(ServerPlugin::new(PostUpdate))
                .set(RepliconSharedPlugin {
                    auth_method: AuthMethod::Custom,
                }),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .finish();
    }

    server_app.connect_client(&mut client_app);

    let client = **client_app.world().resource::<TestClientEntity>();
    for targets in [
        SendTargets::All,
        SendTargets::AllExcept(ClientId::Server),
        SendTargets::Single(client.into()),
    ] {
        server_app.world_mut().write_message(ToClients {
            targets,
            message: Test,
        });
    }

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();
    server_app.exchange_with_client(&mut client_app);

    let messages = client_app.world().resource::<Messages<Test>>();
    assert!(messages.is_empty());
}

#[test]
fn independent_before_started_replication() {
    let mut server_app = App::new();
    let mut client_app = App::new();
    for app in [&mut server_app, &mut client_app] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins
                .set(ServerPlugin::new(PostUpdate))
                .set(RepliconSharedPlugin {
                    auth_method: AuthMethod::Custom,
                }),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .add_server_message::<Independent>(Channel::Ordered)
        .make_message_independent::<Independent>()
        .finish();
    }

    server_app.connect_client(&mut client_app);

    // Spawn entity to trigger world change.
    server_app.world_mut().spawn(Replicated);

    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: Test,
    });
    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: Independent,
    });

    server_app.update();
    server_app.exchange_with_client(&mut client_app);
    client_app.update();
    server_app.exchange_with_client(&mut client_app);

    let messages = client_app.world().resource::<Messages<Test>>();
    assert!(messages.is_empty());

    let independent_messages = client_app.world().resource::<Messages<Independent>>();
    assert_eq!(independent_messages.len(), 1);
}

#[test]
fn different_ticks() {
    let mut server_app = App::new();
    let mut client_app1 = App::new();
    let mut client_app2 = App::new();
    for app in [&mut server_app, &mut client_app1, &mut client_app2] {
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
        ))
        .add_server_message::<Test>(Channel::Ordered)
        .finish();
    }

    // Connect client 1 first.
    server_app.connect_client(&mut client_app1);

    // Spawn entity to trigger world change.
    server_app.world_mut().spawn(Replicated);

    // Update client 1 to initialize their replicon tick.
    server_app.update();
    server_app.exchange_with_client(&mut client_app1);
    client_app1.update();
    server_app.exchange_with_client(&mut client_app1);

    // Connect client 2 later to make it have a higher replicon tick than client 1,
    // since only client 1 will receive a update message here.
    server_app.connect_client(&mut client_app2);

    server_app.world_mut().write_message(ToClients {
        targets: SendTargets::All,
        message: Test,
    });

    // If any client does not have a replicon tick >= the update tick associated with this message,
    // then they will not receive the message until their replicon tick is updated.
    server_app.update();
    server_app.exchange_with_client(&mut client_app1);
    server_app.exchange_with_client(&mut client_app2);
    client_app1.update();
    client_app2.update();

    let messages1 = client_app1.world().resource::<Messages<Test>>();
    assert_eq!(messages1.len(), 1);

    let messages2 = client_app2.world().resource::<Messages<Test>>();
    assert_eq!(messages2.len(), 1);
}

#[derive(Message, Serialize, Deserialize)]
struct Test;

#[derive(Message, Serialize, Deserialize)]
struct Independent;

#[derive(Message, Serialize, Deserialize, MapEntities)]
struct WithEntity(#[entities] Entity);
