use std::mem;

use bevy::{ecs::entity::MapEntities, prelude::*, state::app::StatesPlugin};
use bevy_replicon::{
    prelude::*,
    shared::{
        backend::channels::{ClientChannel, ServerChannel},
        server_entity_map::ServerEntityMap,
    },
    test_app::{ServerTestAppExt, TestClientEntity},
};
use bytes::Bytes;
use serde::{Deserialize, Serialize};

/// Skipping what is empty or unchanged must only save time.
///
/// Two servers go through the same spawns, moves, mutations, messages, disconnects and lost or late
/// packets. One is told to visit every archetype and server message type on every tick, and both
/// have to send the same bytes in the same order. Few entities live at once, so archetypes empty and
/// refill all the time.
///
/// What clients ask for has to reach the server once and in order, unless they leave first.
#[test]
fn skipping_sends_the_same_as_visiting_all() {
    let mut skipping = Session::new(false);
    let mut visiting = Session::new(true);

    for tick in 0..1000 {
        for session in [&mut skipping, &mut visiting] {
            for _ in 0..session.below(4) {
                session.change_entity();
            }
            session.write_messages();

            // Both run the server, so they share a tick with the changes above.
            let index = session.below(session.clients.len());
            match session.below(16) {
                0 => session.toggle_client(index),
                1 => session.reconnect_client(index),
                _ => (),
            }
        }

        assert_eq!(skipping.update(), visiting.update(), "tick {tick}");

        skipping.exchange(true);
        visiting.exchange(true);
    }

    // Clients that join late have to catch up from archetypes that have been idle.
    for index in 0..skipping.clients.len() {
        if skipping.client_entity(index).is_none() {
            skipping.toggle_client(index);
        }
    }
    for _ in 0..4 {
        skipping.update();
        skipping.exchange(false);
    }

    skipping.assert_clients_match();
    assert!(
        skipping.update().is_empty(),
        "acknowledged changes should not be sent again"
    );
}

/// A server and its clients, driven by a fixed sequence of pseudorandom numbers.
struct Session {
    visits_all: bool,
    server: App,
    clients: [App; 3],
    /// Mutations of the last tick that each client receives after those of the next one.
    late: [Vec<Bytes>; 3],
    /// Requests of each client that the server has not read yet.
    in_flight: [Vec<(ClientId, Request)>; 3],
    /// The last entity of each client, which may have left.
    last_clients: [Option<Entity>; 3],
    entities: Vec<Entity>,
    random: u32,
}

impl Session {
    fn new(visits_all: bool) -> Self {
        let app = || {
            let mut app = App::new();
            app.add_plugins((
                MinimalPlugins,
                StatesPlugin,
                RepliconPlugins.set(ServerPlugin::new(PostUpdate)),
            ))
            .replicate::<Value>()
            .replicate::<SparseValue>()
            .replicate_once::<Initial>()
            .add_mapped_server_message::<Naming>(Channel::Ordered)
            .add_server_message::<Independent>(Channel::Ordered)
            .make_message_independent::<Independent>()
            .add_mapped_client_event::<Asking>(Channel::Ordered)
            .add_client_event::<Telling>(Channel::Ordered)
            .init_resource::<Requests>()
            .add_observer(
                |asking: On<FromClient<Asking>>, mut requests: ResMut<Requests>| {
                    requests.push((asking.client_id, Request::Asking(asking.0)));
                },
            )
            .add_observer(
                |telling: On<FromClient<Telling>>, mut requests: ResMut<Requests>| {
                    requests.push((telling.client_id, Request::Telling(telling.0)));
                },
            )
            .finish();
            app
        };

        let mut session = Self {
            visits_all,
            server: app(),
            clients: [app(), app(), app()],
            late: Default::default(),
            in_flight: Default::default(),
            last_clients: Default::default(),
            entities: Vec::new(),
            random: 1,
        };
        session.toggle_client(0);
        session.toggle_client(1);
        session
    }

    fn below(&mut self, limit: usize) -> usize {
        self.random = self
            .random
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        (self.random >> 16) as usize % limit
    }

    fn client_entity(&self, index: usize) -> Option<Entity> {
        self.clients[index]
            .world()
            .get_resource::<TestClientEntity>()
            .map(|client| **client)
    }

    fn toggle_client(&mut self, index: usize) {
        if self.client_entity(index).is_some() {
            self.late[index].clear();
            self.in_flight[index].clear();
            self.invalidate_scan();
            self.server.disconnect_client(&mut self.clients[index]);
        } else {
            self.reconnect_client(index);
        }
    }

    /// Connects a client. If it was connected, the server sees both in the same tick.
    fn reconnect_client(&mut self, index: usize) {
        self.late[index].clear();
        self.in_flight[index].clear();
        let client = &mut self.clients[index];
        if let Some(client_entity) = client.world_mut().remove_resource::<TestClientEntity>() {
            client
                .world_mut()
                .resource_mut::<NextState<ClientState>>()
                .set(ClientState::Disconnected);
            client.update();
            self.server.world_mut().despawn(*client_entity);
        }

        self.invalidate_scan();
        self.server.connect_client(&mut self.clients[index]);
        self.last_clients[index] = self.client_entity(index);
        self.touch_client(index);
    }

    fn change_entity(&mut self) {
        let kind = self.below(12);
        let value = self.below(1000) as u32;
        if self.entities.is_empty() || kind == 0 && self.entities.len() < 4 {
            let entity = self.server.world_mut().spawn((Replicated, Value(value)));
            self.entities.push(entity.id());
            return;
        }

        let index = self.below(self.entities.len());
        let mut entity = self.server.world_mut().entity_mut(self.entities[index]);
        match kind {
            0 | 1 => {
                entity.despawn();
                self.entities.swap_remove(index);
            }
            2 => {
                entity.insert(SparseValue(value));
            }
            3 => {
                entity.remove::<SparseValue>();
            }
            4 => {
                entity.insert(Initial(value));
            }
            5 => {
                entity.remove::<Initial>();
            }
            6 => {
                entity.insert(Unrelated);
            }
            7 => {
                entity.remove::<Unrelated>();
            }
            8 => {
                if let Some(mut sparse) = entity.get_mut::<SparseValue>() {
                    sparse.0 = value;
                }
            }
            9 => {
                // Replicated only once, so clients must not be told.
                if let Some(mut initial) = entity.get_mut::<Initial>() {
                    initial.0 = value;
                }
            }
            _ => entity.get_mut::<Value>().unwrap().0 = value,
        }
    }

    /// Writes messages of two types in turn, some of them to a client that has left or will leave
    /// before the tick ends.
    fn write_messages(&mut self) {
        for _ in 0..self.below(3) {
            let index = self.below(self.clients.len());
            let targets = match (self.below(3), self.last_clients[index]) {
                (0, Some(client)) => SendTargets::Single(client.into()),
                (1, Some(client)) => SendTargets::AllExcept(client.into()),
                _ => SendTargets::All,
            };

            if let Some(entity) = self.entity_to_name() {
                let message = Naming(entity);
                self.server
                    .world_mut()
                    .write_message(ToClients { targets, message });
            } else {
                let message = Independent(self.below(1000) as u32);
                self.server
                    .world_mut()
                    .write_message(ToClients { targets, message });
            }
        }
    }

    /// The entity may be gone when the tick ends, or was never replicated.
    fn entity_to_name(&mut self) -> Option<Entity> {
        match self.below(8) {
            0 if !self.entities.is_empty() => {
                let entity = self.entities.pop().unwrap();
                self.server.world_mut().despawn(entity);
                Some(entity)
            }
            1 => {
                let world = self.server.world_mut();
                let entity = world.spawn((Replicated, Value(0))).id();
                world.despawn(entity);
                Some(entity)
            }
            2..=4 => self.entities.first().copied(),
            _ => None,
        }
    }

    /// Lets a client ask for something. The entity may be gone before the server reads it.
    fn write_requests(&mut self, index: usize, client: Entity) {
        for _ in 0..self.below(3) {
            let asks = self.below(2) == 0;
            let value = self.below(1000) as u32;
            let entity = self.entities.first().copied().filter(|_| asks);
            let world = self.clients[index].world_mut();
            let to_client = world.resource::<ServerEntityMap>().to_client();
            let client_entity = entity.and_then(|entity| to_client.get(&entity).copied());
            let request = if let (Some(entity), Some(client_entity)) = (entity, client_entity) {
                world.client_trigger(Asking(client_entity));
                Request::Asking(entity)
            } else {
                world.client_trigger(Telling(value));
                Request::Telling(value)
            };
            self.in_flight[index].push((client.into(), request));
        }
    }

    /// Makes the next tick visit every archetype and server message type, if this session is told to.
    fn invalidate_scan(&mut self) {
        if !self.visits_all {
            return;
        }

        for index in 0..self.clients.len() {
            self.touch_client(index);
        }
        let world = self.server.world_mut();
        world
            .resource_mut::<Messages<ToClients<Naming>>>()
            .set_changed();
        world
            .resource_mut::<Messages<ToClients<Independent>>>()
            .set_changed();
    }

    /// Any insertion on a client makes the server visit every archetype.
    fn touch_client(&mut self, index: usize) {
        if let Some(client) = self.client_entity(index) {
            self.server.world_mut().entity_mut(client).insert(Unrelated);
        }
    }

    /// Runs a tick and returns everything the server wants to send.
    fn update(&mut self) -> Vec<(Entity, usize, Bytes)> {
        self.invalidate_scan();
        self.server.update();

        // Requests are handled type by type, in the order the types were registered.
        let mut requests = Vec::new();
        for sent in &mut self.in_flight {
            requests.append(sent);
        }
        requests.sort_by_key(|(_, request)| matches!(request, Request::Telling(_)));
        let received = mem::take(&mut *self.server.world_mut().resource_mut::<Requests>());
        assert_eq!(received.0, requests);

        let messages = self.server.world().resource::<ServerMessages>();
        messages
            .iter_sent()
            .map(|(client, channel, message)| (client, channel, message.clone()))
            .collect()
    }

    /// Delivers packets both ways. If `lossy`, a third of the mutations and acknowledgments is lost,
    /// another third of the mutations comes too late, and clients ask for something.
    fn exchange(&mut self, lossy: bool) {
        let mutations = usize::from(ServerChannel::Mutations);
        for index in 0..self.clients.len() {
            let fate = self.below(3);
            let lose_acks = self.below(3) == 0 && lossy;
            let Some(client_entity) = self.client_entity(index) else {
                continue;
            };

            let late = mem::take(&mut self.late[index]);
            if lossy && fate != 0 {
                let mut messages = self.server.world_mut().resource_mut::<ServerMessages>();
                messages.retain_sent(|(client, channel, message)| {
                    if *client != client_entity || *channel != mutations {
                        return true;
                    }
                    if fate == 1 {
                        self.late[index].push(message.clone());
                    }
                    false
                });
            }

            if lossy {
                self.write_requests(index, client_entity);
            }
            let client = &mut self.clients[index];
            self.server.exchange_with_client(client);
            let mut messages = client.world_mut().resource_mut::<ClientMessages>();
            for message in late {
                messages.insert_received(mutations, message);
            }
            client.update();
            if lose_acks {
                let mut messages = client.world_mut().resource_mut::<ClientMessages>();
                let sent = messages.drain_sent().collect::<Vec<_>>();
                for (channel, message) in sent {
                    if channel != usize::from(ClientChannel::MutationAcks) {
                        messages.send(channel, message);
                    }
                }
            }
            self.server.exchange_with_client(client);
        }

        // Transports drop what is left: messages to clients that are gone.
        let mut messages = self.server.world_mut().resource_mut::<ServerMessages>();
        messages.drain_sent().for_each(drop);
    }

    fn assert_clients_match(&self) {
        for client in &self.clients {
            let to_client = client.world().resource::<ServerEntityMap>().to_client();
            assert_eq!(to_client.len(), self.entities.len());
            for entity in &self.entities {
                let server_entity = self.server.world().entity(*entity);
                let client_entity = client.world().entity(to_client[entity]);
                assert_eq!(client_entity.get::<Value>(), server_entity.get::<Value>());
                assert_eq!(
                    client_entity.get::<SparseValue>(),
                    server_entity.get::<SparseValue>()
                );
                assert_eq!(
                    client_entity.contains::<Initial>(),
                    server_entity.contains::<Initial>()
                );
            }
        }
    }
}

#[derive(Component, Debug, Deserialize, PartialEq, Serialize)]
struct Value(u32);

#[derive(Component, Debug, Deserialize, PartialEq, Serialize)]
#[component(storage = "SparseSet")]
struct SparseValue(u32);

#[derive(Component, Deserialize, Serialize)]
struct Initial(u32);

#[derive(Component)]
struct Unrelated;

#[derive(Deserialize, MapEntities, Message, Serialize)]
struct Naming(#[entities] Entity);

/// Clients get it at once, without waiting for the changes of its tick.
#[derive(Deserialize, Message, Serialize)]
struct Independent(u32);

#[derive(Clone, Deserialize, Event, MapEntities, Serialize)]
struct Asking(#[entities] Entity);

#[derive(Deserialize, Event, Serialize)]
struct Telling(u32);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Request {
    Asking(Entity),
    Telling(u32),
}

/// What the server got from its clients, in this order.
#[derive(Default, Deref, DerefMut, Resource)]
struct Requests(Vec<(ClientId, Request)>);
