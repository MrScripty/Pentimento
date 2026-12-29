//! Identity allocation, object lifecycle and geometry queries on detached documents.
use super::*;

impl ObjectDocument {
    pub(super) fn triangles(&self) -> Result<MeshDocument, String> {
        match (&self.mesh, &self.surface) {
            (Some(mesh), None) => Ok((**mesh).clone()),
            (None, Some(surface)) => MeshDocument::capture(&surface.0.to_bevy_mesh()),
            _ => Err("The object has inconsistent geometry".into()),
        }
    }
}

impl ProjectDocument {
    pub(super) fn index_of(&self, id: &str) -> Result<usize, String> {
        let parsed = id
            .parse::<u64>()
            .ok()
            .filter(|i| i.to_string() == id)
            .ok_or("Expected a decimal project object ID")?;
        self.objects
            .iter()
            .position(|o| o.id == parsed)
            .ok_or_else(|| format!("No object with ID {id}"))
    }

    pub(super) fn object(&mut self, id: &str) -> Result<&mut ObjectDocument, String> {
        let index = self.index_of(id)?;
        Ok(Arc::make_mut(&mut self.objects[index]))
    }

    pub(super) fn geometry(&self, id: &str) -> Result<Outcome, String> {
        let object = &self.objects[self.index_of(id)?];
        Ok(Outcome::Geometry {
            mesh: Box::new(object.triangles()?.into()),
            bind: object.animation.as_ref().map(|a| a.bind.clone()),
            rig: object.animation.as_ref().map(|a| a.rig.clone()),
        })
    }

    fn allocate_object(&mut self) -> Result<(u64, String), String> {
        let id = self.next_object_id;
        self.next_object_id = id.checked_add(1).ok_or("Project IDs exhausted")?;
        self.object_counter = self
            .object_counter
            .checked_add(1)
            .ok_or("Selection IDs exhausted")?;
        Ok((id, format!("object_{}", self.object_counter)))
    }

    pub(super) fn add_mesh(
        &mut self,
        name: String,
        position: [f32; 3],
        mesh: MeshDocument,
    ) -> Result<(), String> {
        let (id, selectable) = self.allocate_object()?;
        self.objects.push(Arc::new(ObjectDocument {
            id,
            name: Some(name),
            selectable: Some(selectable),
            translation: position,
            rotation: Quat::IDENTITY.to_array(),
            scale: [1.; 3],
            hidden: false,
            mesh: Some(Arc::new(mesh)),
            material: MaterialDocument::capture(
                &crate::add_object::plain_material(),
                &Assets::default(),
                &mut TextureTable::default(),
            )?,
            canvas: None,
            projection: None,
            paintable: None,
            mesh_uv: None,
            uv_layers: None,
            sculpt: None,
            surface: None,
            polygons: None,
            guides: None,
            painted_height: None,
            material_graph: None,
            animation: None,
        }));
        Ok(())
    }

    pub(super) fn editable_copy(
        &mut self,
        source: &str,
        name: String,
        position: [f32; 3],
        size: Option<[u32; 2]>,
    ) -> Result<(), String> {
        self.duplicate(source, name, position, true)?;
        let object = Arc::make_mut(self.objects.last_mut().expect("just added a copy"));
        let mesh = object.mesh.as_ref().ok_or("Missing triangle copy")?;
        if !mesh.has_uv1() && !mesh.has_colors() {
            return Ok(());
        }
        if object
            .projection
            .as_ref()
            .is_some_and(|p| !p.layers.is_empty())
        {
            return Err("Commit the projection before converting the mesh".into());
        }
        let painted = match object.paintable {
            Some((_, StorageDocument::Uv(w, h))) => Some((w, h)),
            Some(_) => return Err("Choose an object with UV paint".into()),
            None => None,
        };
        let mut world = blank_world();
        let mut material = object
            .material
            .local_material(&self.textures, &mut world.resource_mut::<Assets<Image>>())?;
        let result = crate::editable::prepare(
            &mut world,
            (**mesh).clone().restore(),
            &mut material,
            painted,
            size,
        )?;
        if mesh.has_colors() {
            object.material = MaterialDocument::capture_local(
                &material,
                world.resource::<Assets<Image>>(),
                &mut self.textures,
            )?;
        }
        object.mesh = Some(Arc::new(MeshDocument::capture(&result)?));
        Ok(())
    }

    pub(super) fn duplicate(
        &mut self,
        source: &str,
        name: String,
        position: [f32; 3],
        triangles: bool,
    ) -> Result<(), String> {
        let mut object = (*self.objects[self.index_of(source)?]).clone();
        if triangles {
            if object.canvas.is_some() {
                return Err("Choose a mesh object to make a triangle copy".into());
            }
            if object.mesh.is_none() {
                object.mesh = Some(Arc::new(object.triangles()?));
            }
            object.animation = None;
            object.polygons = None;
            object.guides = None;
            object.sculpt = None;
            object.surface = None;
        }
        let (id, selectable) = self.allocate_object()?;
        object.id = id;
        if object.selectable.is_some() {
            object.selectable = Some(selectable);
        }
        object.name = Some(name);
        object.translation = position;
        if let Some(canvas) = &mut object.canvas {
            canvas.plane_id = self.next_plane_id;
            self.next_plane_id = self
                .next_plane_id
                .checked_add(1)
                .ok_or("Canvas IDs exhausted")?;
        }
        if let Some((mesh, _)) = &mut object.paintable {
            *mesh = self.next_mesh_id;
            self.next_mesh_id = self
                .next_mesh_id
                .checked_add(1)
                .ok_or("Mesh IDs exhausted")?;
        }
        self.objects.push(Arc::new(object));
        Ok(())
    }

    pub(super) fn remove_object(&mut self, id: &str) -> Result<(), String> {
        let index = self.index_of(id)?;
        let object = &self.objects[index];
        if let Some(canvas) = &object.canvas {
            let plane = canvas.plane_id;
            if self
                .objects
                .iter()
                .filter_map(|item| item.projection.as_ref())
                .any(|target| target.layers.iter().any(|(source, _)| *source == plane))
            {
                return Err("This canvas supplies projected paint. Clear its projections before deleting it".into());
            }
            if self.active_canvas == Some(plane) {
                self.active_canvas = None;
                self.live_projection = false;
            }
        }
        if self.uv_receiver == Some(object.id) {
            self.uv_receiver = None;
        }
        self.objects.remove(index);
        Ok(())
    }

    pub(super) fn set_camera(&mut self, camera: Camera) -> Result<(), String> {
        let view = self
            .view
            .get_or_insert_with(|| ViewDocument::capture(&crate::OrbitCamera::default()));
        view.target = camera.target;
        view.distance = camera.distance;
        view.yaw = camera.yaw;
        view.pitch = camera.pitch;
        if !view.valid() {
            return Err(
                "Use finite camera coordinates and a distance within the project zoom range".into(),
            );
        }
        Ok(())
    }
}

// UV layout changes can come from either sculpting or polygon editing.
impl ObjectDocument {
    pub(super) fn paint_area(
        &self,
        textures: &[ImageDocument],
    ) -> Result<Option<(u32, u32)>, String> {
        if self
            .projection
            .as_ref()
            .is_some_and(|p| !p.layers.is_empty())
        {
            return Err("Move projected paint to UV layers before changing topology".into());
        }
        let size = match self.paintable {
            Some((_, StorageDocument::Uv(w, h))) => Some((w, h)),
            Some(_) => return Err("Rebuilding requires UV paint or an unpainted surface".into()),
            None => self.material.texture_size(textures),
        };
        Ok(size)
    }
    pub(super) fn transfer(
        &mut self,
        textures: &mut Vec<ImageDocument>,
        (width, height): (u32, u32),
        movement: &crate::mesh_edit::detached::Moved,
    ) -> Result<(), String> {
        use crate::mesh_edit::detached::Moved;
        if let Some(d) = &mut self.uv_layers {
            let d = Arc::make_mut(d);
            *d = d.recipes(|_| false);
            match movement {
                Moved::All(_, places) => crate::uv_layer_scene::carry_layers(d, places),
                Moved::Few(moves) => d.move_texels(moves)?,
            }
        }
        if let Some(d) = &mut self.mesh_uv {
            match movement {
                Moved::All(_, places) => {
                    d.pixels = painting::surface_fill::carry(places, &d.pixels, width).into();
                    painting::pixel_filter::keep_valid(&mut d.pixels, None);
                }
                Moved::Few(moves) => {
                    painting::surface_fill::carry_some(moves, &mut d.pixels, width, |value| {
                        let mut pixel = [value];
                        painting::pixel_filter::keep_valid(&mut pixel, None);
                        pixel[0]
                    });
                }
            }
            d.display_bound = d.pixels.iter().any(|p| p[3] > 0.);
        }
        self.material
            .carry_textures(textures, movement, (width, height))
    }
}
